# ROOM and Runtime: independent verification

Source audited at `614213e1`, matching the report. No source files, builds, or tests were changed or run. Every cited production line was opened. Conclusions are source-tracing results, not reproduction results.

## Scope and overall assessment

ROOM-04, ROOM-05, and ROOM-06 are mostly sound. ROOM-02 contains a real abort defect, but its controller simplification is contradicted by integration tests. ROOM-03's abstraction as written changes a deliberate leave/rejoin behavior. ROOM-07 correctly identifies a Dart/core mismatch but proposes an unsafe replacement. ROOM-01 needs two ownership/order corrections.

Paths below are relative to the audited checkout. `room/` means `rust/telepathy-core/src/internal/room/`, `runtime/` means the sibling directory, and `internal/` means their parent.

### ROOM-01: confirmed with changes

**Evidence and invariants.** The cited lines support the split ownership and lock ordering. The canceled-active window is real: `controller.rs:615-635` cancels and awaits before `registry.rs:637-640` calls `finish`. Four of the five query sites cited filter cancellation. The additional `current_generation` and `contains` queries do not, although `contains` deliberately retains membership during teardown. There are six registry tests, not five. The stated 13 callers actually enumerate 14 (including `audio.rs:302`). The 2026-12-18 actor plan, line 136, explicitly preserves pending admission, cancellation, and published state, so collapsing their representation is compatible with the plan.

**Break the proposal.** First, the proposed `Preparing { admit: false }` plus `abandon(owner)` that leaves any preparing entry in place can preserve a controller-less dead room. Order: manager drain revokes admission; `register_controller` is canceled at `join.rs:222-228`; the join guard drops without releasing because `controller_spawned` is true in this ordering (or stale after a completed controller); no controller calls `finish`. `current_generation` must not report that preparing entry forever. Drop an unspawned preparing entry unconditionally. If `abandon` finds a spawned preparing entry, cancel it and replace it with `Retiring` until `finish`; a controller failure can already have cleared the slot. Preserve exact generation and owner matching on every cleanup.

Second, `live() -> Option<Guard<Room>>` cannot safely be exposed as a synchronous guard across the proposed code: a general guard would let later callers hold it across an await. Prefer a cloned `RoomView` (identity, sender, cancellation, members as required) under a narrow lock. Returning `Sender` and `CancellationToken` clones is enough for current call sites.

**Size.** Replacing the active `RwLock`, pending `Admission`, and guard flags with one synchronous registry plausibly removes 40-80 production lines, not the precise 60-80 implied by the report. `await_handshake` still needs an enabled `Notify` loop and `Retiring` handling. No removal can be claimed for the join protocol itself.

**Smaller useful version.** Keep `Admission` and the current handoff. Add `retire()`, called before the first cleanup await, and replace all active queries with one canceled-aware snapshot helper. This captures the “one meaning of live” benefit without rebuilding publication.

**Confidence:** high in the window; medium in a safe single-lock design until the late-spawn cases above are encoded in tests.

### ROOM-02: confirmed with changes

**Evidence and platform.** `room/mod.rs:78-84` does make abort a no-op for the default Flutter build. `runtime/mod.rs:14-20,27-35` shows three handle backends. The non-wasm Flutter handle is `tokio::task::JoinHandle` in flutter_rust_bridge 2.13.0 `rust_async/io.rs:3-6`; `runtime::web_task::JoinHandle` is only a oneshot receiver at `runtime/mod.rs:62-83`. Thus native Flutter can abort, wasm cannot through this handle. `tokio::JoinHandle::abort` schedules cancellation; it does not synchronously establish that destructors have run.

**Break the proposal.** Removing `operation` from the live controller breaks `room/lifecycle.rs:544-623`, which cancels the operation after publication and while `notify_members` is still pending, and `cancelled_room_interrupts_gated_peer_output_setup` at lines 625-735, which cancels after a peer handshake. The actor plan line 81 also requires separate per-operation abandonment. The report's “bridge before spawn” leaves post-publication cancellation unresolved.

**Smaller version.** Implement `JoinHandle::abort()` for both native variants and a documented no-op for wasm. Keep `PeerLocal` for a timeout only after connection removal. Change the comment to describe scheduled abortion and detach semantics on wasm. Parent the runtime revision token to `stop_manager`, then remove only redundant paired root checks. Keep operation cancellation through the whole caller/controller handoff, including publication acknowledgement. Audit error precedence where biased selects change simultaneous outcomes.

**Size.** Abort support is roughly 10-20 added lines, including comments. Token parenting and removal of redundant root arms may remove 10-25 production lines. The controller field removal should be rejected, not counted. Proposed `FuturesUnordered` cleanup changes concurrent wait behavior and belongs in ROOM-03, not this token change.

**Confidence:** high on the cfg bug and supported platforms; high against removing operation; medium on exact token simplification until precedence tests are enumerated.

### ROOM-03: confirmed with changes

**Evidence and existing invariant.** The four duplicated blocks are present at the cited ranges. A `Legs` owner and one retirement helper are worthwhile. The claim that guard `Deref` can disappear solely because pre-publication joins cannot arrive is unsupported: `room/registry.rs:181-183` admits strangers before publication, `await_handshake` waits at lines 315-340, and publication cancels admission completion at lines 373-404. A queued handshake can therefore send a `Join` before the publication acknowledgement. The actor plan line 146 explicitly retains ready → publish → acknowledge.

**Break the proposal.** Ordinary `Leave` removes audio output and closes the connection intentionally. `room/lifecycle.rs:3600`, `room_goodbye_rearms_a_persistent_session_for_peer_rejoin`, tests retaining the session and renegotiating on it. The audit's generic `retire(...)` closes the connection in all four call sites, which would defeat that healing path. Keep distinct “remote leg ended” and “locally reject/replace” operations, or parameterize close behavior explicitly. `admission_failed` must preserve peer-to-id rollback exactly.

**Size.** `Legs` plus shared cancel/remove/join logic can remove about 25-55 production lines, rather than 50-70 if connection-close semantics are retained. Combining all teardown joins under one wall-clock deadline is behavior changing: the report's “5 s + 5 s” is not strictly true if a statistics handle cannot be aborted on wasm and that await is outside the aggregate timeout. No reduction should be claimed until terminal-error preservation is designed.

**Smaller useful version.** Introduce `Legs`, use it for both indexes and rollback, and factor cancellation/removal/join classification. Do not split the publication protocol or unify close behavior. Separately join all input/output handles with one aggregate deadline, retaining handles until their actual completion wherever abort is unavailable.

**Confidence:** high in duplication and sequential bound; medium in a safe consolidated teardown because error handling differs for statistics.

### ROOM-04: confirmed with changes

**Evidence and ordering.** `registry.rs:185-191` has one production caller, `media/audio.rs:302`. Direct room matches bypass `setup_direct_call`: incoming takes `RoomMatch` at `negotiation/incoming.rs:54-58,161`; outgoing checks `RoomCall` at `outgoing.rs:300-304`. Audio tests require the exclusive `AudioTest` slot at `internal.rs:516-518`. `finish` clears active before slot release at `registry.rs:208-212`. The remaining direct calls cannot normally acquire a direct slot while the published room owns `RoomCall`. The controller's hard-coded room codec and wire remote sample rate are at `controller.rs:162,378`. Claimed removal is therefore supported.

**Do not drop the side effect.** `join.rs:118-131` also runs `ensure_web_input` through `media/audio.rs:222-223`; `setup_input` consumes that exact owner's wrapper at lines 150-160. The new `open_room_input` must preserve that operation, cancellation, and slot ownership. `web-microphone-owned-by-the-call-slot-2026-12-22.md` makes this a required invariant. Do not assume no blocking yield is needed on wasm.

**Reachability caveat.** The implication “active is Some implies slot is RoomCall” has a temporary exception documented by `registry.rs:691-694`: a failed controller may release the slot while its pending guard still exists. That test concerns pending, not published, state, so it does not supply a production counterexample. A sound implementation should retain this as a regression test and state the lifecycle invariant, rather than rely on a whole-crate grep alone.

**Size.** Counted deletion sites are roughly 20-30 production lines: early-state getter/field/publication argument and fixture about 18, `setup_direct_call` plumbing 10-20, join query/yield about 10-15, plus parameters across direct/audio-test callers. Add 6-12 for room-specific input opening. Net removal of 30-50 production lines is plausible. Test fixture removals are separate.

**Smaller version:** the proposed removal is already the right size. Keep a single wasm-only open helper instead of exposing general room input setup. Confidence: high, including preservation of the wasm requirement.

### ROOM-05: confirmed with changes

**Evidence.** The maps are updated together at `iteration.rs:178-183,255-262`. Decisions span lines 219-268. `room_dials.rs` does provide a useful pure-policy comparison and synthetic-clock tests. Contact-removal C10 is `contact_removal.rs:175`, not a generic “C10” citation in the audit's verification text.

**Break the proposal.** `Decision::Launch { fresh }` needs the concrete attempt id and `PeerScope`; obtaining the scope mutates runtime intent at `intent.rs:327-353`. Stale submitted attempts and self/existing/room-in-flight cases complete the directory attempt, not just return `Ignore`. A deferred redial also must overwrite only the latest deferred attempt and preserve the running attempt's completion. `room-dial-reconciliation-2026-07-28.md` documents why in-flight workers must outrank realized sessions.

**Size.** The three-map struct plus decision extraction is production neutral to +30 lines, not predictably exactly zero. Unit tests of realistic outcomes likely add 80-130 lines. Avoid a callback-heavy interface that reproduces manager internals in the unit harness.

**Smaller useful version:** replace the three maps with `HashMap<PublicKey, RunningDial>` and add focused methods for insert/defer/exit. Extract branching only if tests can drive directory outcomes without a fake endpoint. Confidence: high in map consolidation, medium in the proposed decision API.

### ROOM-06: confirmed with changes

**Evidence.** The second identity copy and random fallback are at `intent.rs:29-30,585-601`. The actual peer-id callers are `bootstrap.rs:75`, `negotiation/mod.rs:93`, `outgoing.rs:214`, and `call/controller/mod.rs:367`; the report omits outgoing and names negotiation mod as if exhaustive. `set_identity` writes desired and current together, but manager startup only sets current after endpoint setup at `manager/mod.rs:270`. A drain of an old iteration could still execute a caller after a new desired identity is installed, so the claim that the copies are necessarily equal at all reads is too broad.

**Break the proposal.** Returning a newly desired identity during an old iteration's drain could change collision and dial decisions for the old endpoint. A robust replacement stores identity with the iteration/session directory and passes that immutable snapshot to its workers. Alternatively retain current identity until the old iteration finishes and justify startup callers. Do not merely replace the lock with `desired_runtime`.

Token identity is supported by tokio-util 0.7.20 `cancellation_token.rs:125-133`. `PeerScope` can hold the token instead of a numeric revision, and `submit_if_current` can compare it with the live entry. Parent-child tokens are not equal, as required. `holders` remains necessary for stranger eviction.

**Size.** Token substitution removes roughly 10-20 production lines and changes directory signatures/tests. Identity-copy removal is neutral to -10 once a snapshot is threaded, but not safely bundled as a mechanical lock deletion. Combined estimate -10 to -30, not guaranteed -20 to -25.

**Smaller version:** do token identity first. Keep the identity lock until an immutable per-iteration identity snapshot replaces it. Confidence: high for token identity, medium for identity snapshot ownership.

### ROOM-07: overstated — real bug, unsafe replacement

**Evidence.** `profiles_controller.dart:481-493` persists and updates `_activeProfile` before `commit()`. Failure enters only `finally` at lines 494-497. The test at `profiles_controller_test.dart:266-281` explicitly expects beta to remain selected in memory and storage after commit failure. `intent.rs:622-630` refuses before replacement only for an unstarted manager; setup failure, supersession, or shutdown can happen after `replace_desired_runtime_infallible` at lines 624-626. Therefore the broad claim “the core keeps running profile A” is true only for pre-replacement refusal. On other commit failures the core may already target B, and rollback to A needs a real backend switch. The report's proposed Dart catch only for `DartError` is also incomplete because tests use other thrown types and the controller does not catch today.

**Contradicted invariants.** The actor plan line 75 and line 162 require retaining the prepared session gate and forbid shortening the prepared lease. The prepared-switch solution document requires durable selection before activation, revision-specific readiness, and ownership through commit. Replacing this with one call is a product/API redesign, not a simple cleanup.

**Break the replacement.** `start_manager` is nonblocking (`flutter.rs:84-88` and `main.dart:248-256`), so requiring `manager_started` inside the new call would allow desired runtime replacement before the first spawn, recreating facade-2/C17. `await_runtime_applied` cannot supply the “before touching desired” guarantee on its own. Active-profile deletion calls the same switch before deleting the old profile (`profiles_controller.dart:412-417`); naive failure rollback to that old profile can restore the durable selection without restoring a still-needed deletion transaction. It also changes the documented “profile switch excludes calls during persistence” behavior and every queued-switch test.

**Size.** The proposed -120 to -160 Rust and -200 to -280 test lines cannot be credited until a correct transaction exists. A new API still needs pre-start readiness acquisition, call-slot exclusion, supersession, and rollback tests. Most deleted gate tests would need replacements.

**Smaller useful version:** keep prepare/commit. Add a controller-level failed-commit reconciliation API that restores the previous identity and contacts and awaits readiness, with the same serialized profile queue. Define what happens when that restoration also fails, and cover pre-start, setup-failure, shutdown, and active-profile-deletion cases. Alternatively document terminal commit failure as unrecoverable and restart from the persisted selection. Either way, do not claim a universal Dart/core invariant that current Rust does not provide.

**Confidence:** high in the frontend inconsistency and pre-start reproduction; medium in the desired recovery semantics, which require a product decision.

## Additional findings

### ROOMX-01: A finished output leaves a stale peer mapping that suppresses the next leave

- Kind: bug class, redundancy
- Evidence: `room/controller.rs:36-50` owns both maps. Completion removes only `connections` at lines 537-567. It does not remove `peer_connections`. The next join installs a new id at lines 392-402. When the persistent session later sends `Leave`, lines 475-480 require the old id and ignore it at lines 509-515.
- Cost today: output ends; handshake sends a later leave on its retained session; rejoin installs connection B; the old leave for A is ignored. Online membership can remain stale and B's eventual leave is suppressed by the stale A id. This ordering is possible because goodbye deliberately preserves the session for rejoin, as tested by `room_goodbye_rearms_a_persistent_session_for_peer_rejoin`.
- Proposal: `Legs::complete(id)` removes the connection and conditionally removes the peer index only when it still points to that id. A replacement may not erase the newer mapping. Have all removal paths go through this type.
- Invariants to keep: stable-id identity is valid only while the `Connection` is retained; stale leaves cannot remove a newer connection; retained sessions remain available for rejoin. See `room-connection-tombstone-address-reuse-2026-12-01.md`.
- Bug classes closed: stale membership after output completion and a subsequent rejoin.
- Size: 5-12 production lines plus one `Legs` method; 60-100 integration-test lines. Two files if the regression is added to `room/lifecycle.rs`.
- Risk: low, no wire, storage, or FRB changes.
- Verification: add a deterministic unit test for completion → replacement → old leave → new leave, and a full room regression that independently completes the output task before a peer leave/rejoin. Existing lifecycle tests do not assert this sequence.
- Confidence: high in the missing transition; the full network reproduction was not run.

### ROOMX-02: Device query and callback failures are erased by `join_room`'s success result

- Kind: API shape, bug class
- Evidence: `join.rs:118-123` returns sample-rate errors, but controller `setup_input` failures drop `ready_sender` at `controller.rs:169-176`; `join.rs:162-168` converts that closure into `Ok(())`. Publication cancellation at `join.rs:170-199` also discards any stored terminal error. The outcome is emitted only later at `controller.rs:108-113`.
- Cost today: `media/device_failures.rs:447-553` demonstrates that a synchronous stale-device query is returned and no `CallEnded` should be emitted, while `room_input_setup_synchronous_failure_clears_state_and_releases_slot` covers the separate callback path. Thus equivalent input-device failures produce different public outcomes depending on which setup phase observes them.
- Proposal: distinguish cancelled/abandoned joins from controller setup failure. The ready oneshot should carry a typed setup outcome (including “failed before publication”), and the controller should transfer ownership of its terminal error exactly once. Return a pre-publication device error from the join, with no duplicate `CallEnded`. Post-publication errors keep the callback path.
- Invariants to keep: cancellation returns successful no-op; local user hangup stays silent; only whoever releases ownership reports an ended call; terminal callbacks follow slot release; dropped joins cannot orphan input.
- Bug classes closed: silent input setup failure and phase-dependent error reporting.
- Size: 20-40 production lines in `room/join.rs`, `room/controller.rs`, and outcome types; 40-80 test lines.
- Risk: medium, native/FRB behavior changes although signatures can stay unchanged.
- Verification: parameterize stale-input tests across query and open phases, including dropped join and hangup. Existing tests assert the two current behaviors separately, not equivalence.
- Confidence: high that the error is discarded; medium on whether compatibility requires callback-only reporting instead.

### ROOMX-03: A joining session can be admitted, then replaced before the controller installs it

- Kind: bug class
- Evidence: the controller checks `is_current` before device setup at `controller.rs:281-289`, then awaits `setup_output` at lines 308-327. It inserts and acknowledges at lines 392-405 without another currency check. `session/room_handshake.rs:86-90` checks active generation, not the session id, and marks admitted at line 92.
- Cost today: replacement can take the directory during a slow output open. The stale session is then admitted, `complete_room_replacement` runs against it, and the new current session is not necessarily the room leg. This is the same publication-after-wait pattern guarded elsewhere by the actor plan's “recheck after waits” rule.
- Proposal: revalidate the joining session immediately before inserting/acknowledging, after the last await. Prefer a directory admission turn that atomically checks currency and transfers replacement responsibility. On staleness, abort without admitting or completing replacement.
- Invariants to keep: predecessor remains available until replacement admission; `complete_room_replacement` happens only on the admitted current session; generation alone does not authenticate a session.
- Bug classes closed: stale room leg admitted after session collision.
- Size: 5-15 production lines if a second directory check suffices; 50-100 test lines.
- Risk: medium, race-sensitive but no wire/API shape change.
- Verification: gate output open, replace the session, release the gate, and require `Aborted` with predecessor preservation. No current test covers this exact order.
- Confidence: high in the missing recheck; medium in whether directory insertion is needed to eliminate a remaining await between recheck and acknowledgment.

### ROOMX-04: Join handles remain registered after normal completion

- Kind: redundancy, testability
- Evidence: `room/join.rs:36` stores one handle per controller. Only `join_controllers` removes them at lines 70-79. The manager and room-controller tasks have no completion registration back to this vector. `docs/findings/2026-12-18-network-race-audit/room-media.md:142` already records this retention.
- Cost today: repeated join/leave cycles retain every completed handle and its captured output bookkeeping until shutdown. The vector grows with joins, not live rooms.
- Proposal: give each registered controller an exact id and remove its completed handle from shared registration when it exits, while retaining an unfinished handle across a canceled shutdown waiter. A small completion stream or shared completed-id set avoids moving unfinished handles into a local drain list.
- Invariants to keep: registration is sealed before shutdown joins; canceled shutdown leaves unfinished work registered; late spawns cannot appear behind the seal (`cancelled-shutdown-detached-room-controllers-2026-12-19.md`).
- Bug classes closed: unbounded completed-controller accumulation.
- Size: net +10 to +30 production lines for safe completion registration, or neutral if folded into the existing vector protocol.
- Risk: medium because naive removal recreates detached shutdown tasks.
- Verification: many completed joins leaves only live handles; repeat the existing canceled/retried shutdown test. Stress native and wasm, where join handles differ.
- Confidence: high in retention, medium in the minimal safe design.

### ROOMX-05: Native cleanup treats an unavailable worker as if it were stopped

- Kind: bug class, platform behavior
- Evidence: `room/mod.rs:78-84,98-106` attempts abort after a join error/timeout and immediately returns `Terminal`/`PeerLocal`; Flutter native performs no abort. Cleanup releases the room and slot after these waits at `controller.rs:620-644`.
- Cost today: an output task stuck outside cooperative cancellation can continue owning audio resources after room state is cleared. The documented “task itself is aborted before this verdict” invariant is false in the default app. The wasm receiver supplies no abort capability at all.
- Proposal: first fix `JoinHandle::abort` on native Flutter. Track timed-out tasks until actual completion when further shared-resource use would be unsafe, or document and test that every worker has closed its resource-owning connection before the timeout. Do not describe scheduling abort as proof of termination.
- Invariants to keep: timeout remains peer-local; no timed-out task may touch a new generation's devices or connections; wasm teardown remains bounded despite no abort primitive.
- Bug classes closed: resources surviving a supposedly completed teardown.
- Size: 10-25 production lines for the abort platform fix; a stronger wasm ownership protocol is larger and needs measurement before estimating.
- Risk: medium, platform-specific timing and panic behavior.
- Verification: a device-close gate outlasting five seconds must prove native task termination and no next-call interference. Browser testing needs a real stalled worker, not just a compile check.
- Confidence: high in the unsupported invariant; actual resource leakage after timeout depends on the worker's current blocking location.

### ROOMX-06: The controller stops the entire room for a per-peer output open error

- Kind: bug class, API shape
- Evidence: at `controller.rs:328-355`, `setup_output` error aborts the new join, broadcasts `AudioDeviceError` to all existing legs, records terminal error, and breaks the room. The bounded-join policy at `room/mod.rs:39-54` and `room-task-outcome-bounded-timeouts-2026-07-28.md` distinguish peer-local output-task failures from room-wide failures.
- Cost today: one member with an unsupported sample rate or a transient per-peer output failure tears down an otherwise healthy room. This contradicts the blast-radius design used for output task timeout. The room allows heterogeneous peer sample rates at `controller.rs:378`.
- Proposal: classify synchronous per-peer output construction failure as peer-local. Reject that admission, keep existing legs and room ownership, and allow retry/rejoin. Reserve room-wide teardown for input failure, shared uplink failure, or unknown shared-state corruption. If device-wide errors truly require ending every local output, encode that explicitly instead of assuming it.
- Invariants to keep: local microphone/input failure still ends the room; rejected handshakes receive `Aborted`; no half-installed leg remains; terminal events follow slot release.
- Bug classes closed: one peer's output setup ending all healthy peers.
- Size: -10 to +10 production lines by simplifying the failing arm; one focused integration test.
- Risk: medium because it changes existing `stale_output_device_ends_room_call_and_allows_retry` behavior and error UX.
- Verification: two healthy peers plus a third whose output open fails, then succeeds. Existing stale-output test currently expects the room to end and would need an explicit product decision.
- Confidence: high in current behavior; medium in the intended policy, so this needs owner confirmation rather than an unconditional rewrite.

## Coverage

All 15 assigned files were read in full: `room/{mod,join,controller,registry}.rs` (1,824 lines), `runtime/{mod,intent,room_dials,retry}.rs` (1,658), `runtime/manager/{mod,iteration,tests}.rs` (840), `runtime/endpoint{,/tests}.rs` (360), and `runtime/peer_crypto/{mod,tests}.rs` (270), totaling 4,952 lines. All 4,952: yes.

## Verdict table

| Finding | Verdict | Recommended disposition |
| --- | --- | --- |
| ROOM-01 | confirmed with changes | Model dead preparing entries as retiring; narrow snapshots; preserve late-spawn ownership |
| ROOM-02 | confirmed with changes | Fix native abort; keep operation cancellation after publication |
| ROOM-03 | confirmed with changes | Keep ordinary leave open; retain publication guard; reduce estimate |
| ROOM-04 | confirmed with changes | Remove dead state, preserve wasm microphone open and cancellation |
| ROOM-05 | confirmed with changes | Consolidate maps first; policy extraction needs directory/scope outcomes |
| ROOM-06 | confirmed with changes | Token identity is sound; use iteration identity snapshot |
| ROOM-07 | overstated | Real mismatch, unsafe replacement and incomplete failure semantics |

## Summary

The audit's strongest cleanup is ROOM-04: the room's early media configuration is not consumed by direct room negotiation, while its wasm microphone-open side effect must remain. ROOM-02's abort claim is also correct. Native Flutter uses a Tokio join handle, so abort was disabled by an incorrect feature condition. Wasm needs an explicit unsupported-abort policy.

ROOM-03 requires preserving ordinary leave semantics. Its proposed generic close would break the tested persistent-session rejoin path. ROOM-02 similarly cannot remove the caller operation from the live controller because two integration tests cancel it after publication. ROOM-01 can unify state only with a retiring representation for entries whose join caller has disappeared.

The identity-switch finding is real but narrower than reported. Pre-start commit refusal leaves Dart on B and core on A. Failures after desired replacement may instead leave both targeting B while Dart reports failure. The proposed one-call API reopens pre-start readiness, conflicts with the documented prepared-lease design, and complicates active-profile deletion. Keep the capability and add an explicit recovery policy.

I added six findings: stale peer membership after output completion, discarded pre-publication input errors, stale session admission after output setup, retained completed controller handles, timeout cleanup without termination, and room-wide failure for a peer-local output open error. None was dynamically reproduced here. The review opened all cited lines; conclusions are based on control flow, platform definitions, existing tests, and repository design records.
