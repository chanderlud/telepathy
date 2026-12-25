# Whole-system design audit · independent pass · 614213e1

## How the system works now

The longest lived object is the handle. Identity and contact **intent** can outlive a failed endpoint. A **session** is a transport between peers. A direct **call** can span several sessions during collision recovery. A room owns several session legs, including some for people outside contacts. The global call slot excludes other calls, tests and prepared switches. These are five distinct lifetimes. Most of the complexity arises when a shorter lived object has to keep a longer lived decision alive.

Paths below start in `rust/telepathy-core/src/internal/` unless rooted at the project. `internal.rs` is its sibling. The glossary is `docs/CONCEPTS.md`. This pass covers every internal file, plus targeted callers and historical evidence. It is a static review. No builds, tests or source changes.

| Lifetime | Mutable state, synchronization and tasks | End of ownership |
| --- | --- | --- |
| Handle | `internal.rs:85-165` composes devices, audio controls, call ports, room registry and joins, sessions, manager, current directory and frontend events. `runtime/intent.rs:26-159` separates current identity (async RwLock) from desired snapshot, readiness and peer scopes (sync mutex). An async gate serializes prepared switches and starts, Notify wakes readiness waiters. | Stop token seals new work. The manager and room join registries retain handles across cancellation of the shutdown waiter. Observation flush confirms invocation. |
| Endpoint iteration | `runtime/manager/iteration.rs:62-130,135-214` owns endpoint, iteration token, directory task, worker futures, bounded handshake permits, direct attempts and room dial scheduler. Manager receives from an eight-entry starts channel. Each retry gets its own queue even for the same revision. | Close starts, cancel, revoke admission, drain sessions, reset room, join workers, close/join and withdraw directory, close endpoint. |
| Peer and session | `directory/mod.rs:49-119` sends boxed synchronous turns through bounded mpsc with oneshot replies. `directory/state.rs:149-168` owns session map, availability and watch changes. The handle also clones six independently mutable registries. A dial/accept worker becomes the session loop. `session/mod.rs:126-180` mixes UUID, stop/finished tokens, generation-tagged wakes, atomics, a port mutex, video, room predecessor. A monitor posts status. A separate byte-budgeted writer carries ordered frames. | Exact session and candidate IDs control promotion, restoration, retirement and connection close. Dropped reservations wake the directory. A lost connection need not end a pending or accepted call. |
| Call and media | `call/slot.rs:14-96` keeps phase, peer, generation, acceptance, hang-up, connected marker and staged web microphone under one mutex. Session negotiates and drives the direct controller inline. Prompt tasks can park. A held-call expiry task may outlive the session. Bounded call-local queues feed chat and video. Input, output, statistics and video workers handle media. | Close command admission and settle pending work, shut video down, stop audio, decide hold, silence or release and report. Releasing the exact owner precedes a terminal callback. |
| Room | `room/registry.rs:20-75` separates synchronous pending admission from async active publication. Caller and tracked controller exchange readiness, publication and completion. Session handshakes feed a 32-entry queue. Controller owns per-leg output, shared input, statistics and completion signals. | Cancel pending or signal active. Revoke membership, retire legs, join workers, clear matching generation, release owner and deliver terminal state where required. |
| Frontend | `frontend_events.rs:268-379` first-polls ordered callbacks and drives pending replies concurrently. Accept is a decision. Statistics use watch plus a serialized turn. Video has a serial detached forwarder per session. | Call-local charges and cancellable observations expire. Flush does not wait for replies and does not include the separate video or statistics queues. |

## Findings in order of design value

Estimates count logical source edits in production, excluding generated bindings, test additions and mechanical moves. Each uses the cited source spans as an upper envelope and discounts code whose behavior must stay. Ranges overlap and should never be summed. A suggested replacement is a design hypothesis, not measured savings.

### SYS-01: One direct call is reconstructed across several owners

- Kind — bug class
- Evidence — `call/slot.rs:62-96,380-523,669-798` owns the accepted answer and phase. `directory/continuity.rs:17-156` also records live and historical offers. `directory/prompts.rs:82-138,167-279` parks a prompt and cancels expired transfers. `directory/held_call.rs:15-156` coordinates a second mutex, timer and stored terminal notice with the slot. `session/negotiation/mod.rs:109-158` polls every 10 ms during a 500 ms grace. `directory/mod.rs:150-176` exposes these registries outside turns. `call/controller/mod.rs:280-347` owns media shutdown.
- Cost today — Moving a still accepted call requires agreement about the answer, generation, transport, notification, timer and slot. Earlier fixes included prompt transfer (2aad9d69), scoped offers (4f260045), answer lifetime (f8c20eb4), continuity (e56004f9) and sole terminal reporter (9481aff1). SEC-001/013/043 describe overlapping acceptance problems. A new teardown branch has to know all of this.
- Proposal — Keep one synchronous `Occupancy` cell per handle. Its mutually exclusive variants own a direct call, a room lease, an audio-test lease, a switch lease or nothing. Embed `DirectCall` in the direct variant, with immutable local generation and peer. Model outgoing, prompting, accepted, running, awaiting redrive and closing as variants carrying only their valid data. Store the live offer ID, first deadline, current session UUID, prompt cancellation, answer expiry, connected marker and retained notice with this call. Keep transport candidates and bounded peer history (withdrawals, recently seen IDs and prompt throttling) in directory peer entries. A session can propose `attach`, `answer`, `transport_lost`, `withdraw` or `media_stopped` with the exact expected generation and attachment. A stale completion does nothing. The directory still validates and installs a start in one turn. A call decision never awaits or calls the directory while holding the cell. Take effects out of the lock for I/O, timer and callback work. Keep the prompt decision alive with the call, send its answer once to the current attachment, and retire the transfer map. Keep a single timer keyed by live owner/phase and an absolute expiry. Subscribe to candidate or relation change in the same directory turn as the grace decision. Keep the bounded grace. No extra actor.
- Invariants to keep — A matched simultaneous start retains generation. Only the current attachment can consume a live answer, only for that peer and offer and once per allowed replacement. First write, first receipt and first acceptance each start different deadlines. A withdrawal, hang-up, deadline or release revokes authority. Old wire IDs remain withdrawals or history only. Preserve the lower-key collision rule, deferred candidate completion, crossing goodbye handling and scoped operation cancellation. Stage web input against the owner and transfer or drop it once (411ebcd3). Close the old command port and finish media before slot release. The transition that takes the owner issues the sole terminal effect, allowing silent local hang-up. Do not infer that an already running caller always transfers like the answering side.
- Bug classes closed — Orphan prompt/held states, authority outliving its call, double terminal decisions by expiry and retirement, stale transport completion mutating a successor. Effect execution still needs cancellation and failure handling.
- Size — Remove 430–740 lines across roughly 10–15 files, add 370–670 plus tests. Basis is about 150 lines of held-call plumbing, 290 of prompt handling, 85 of outgoing continuity and portions of the slot and negotiation paths. Keep collision and protocol code. A first extract may grow the code.
- Risk — High. Preserve session/3 messages, deadlines and storage. Internal first, no FRB change. Start with the held transition and expiry inside the direct owner, then move live prompt state. Stop if two writable copies are necessary.
- Verification — `call/slot.rs:1159-1240,1601-1812`, `directory/held_call.rs:237-284`, integration `call/accepted_offers.rs:377-584,642-844`, public_start, offer_protocol, negotiation_races and browser microphone cases. Add transition permutations for A→B→C replacement, old completion, withdrawal before attachment, timeout during write, hang-up during setup and release followed immediately by same-peer reacquisition. Assert effects and exact ownership after each step.
- Confidence — High on the split, medium on the replacement. Prototype the accepted-to-held-to-resumed seam and count remaining cross-lock transitions.

### SYS-02: The bridge loses the identity of the call behind a callback

- Kind — API shape
- Evidence — `rust/telepathy-core/src/types.rs:138-145,298-325` carries no call identity on call states. Video identifies peer and video session. `lib/controllers/state_controller.dart:118-213,375-421` creates local attempts and filters active video by peer. `lib/main.dart:163-226` gates events and captures the current attempt locally. `internal.rs:227-306,311-387` separates cancellation of a start from ending the current owner. `frontend_events.rs:280-346` guarantees invocation order, not completion order.
- Cost today — A callback for A that first reaches app logic during same-peer B cannot prove it belongs to A. A callback captured before an await can be checked, but this cannot identify a delayed first arrival. Dart must infer ownership and keep extra pending flags. d77b84e8 and c58c00e9 show why attempts and cancellation exist. This is a missing guarantee, not a reproduced race.
- Proposal — Give StartOperation an opaque request ID available before starting. On admission bind request to a handle-scoped CallId, also present on incoming prompts. Emit an ordered binding before any observation, including on a match with an existing incoming call. Also return the accepted binding or cancelled outcome from start/join for callers missing a binding notification. Send `CallEvent { call_id, state }` and tag video events with the parent ID. Dart records the requested ID synchronously, handles incoming IDs and accepts only matching events. Provide `end_if_current(call_id)` in addition to cancelling a pending request. Keep native compatibility via an adapter where possible.
- Invariants to keep — A request can lose to cancellation before acquisition. Several requests can match one owner. An incoming call has no original local request. The ID survives reattachment and changes on same-peer reacquisition. Do not export an offer ID as authority. Keep the release gate and recheck after UI awaits.
- Bug classes closed — Late old-generation call and video events attributed to the current peer, stale targeted hang-up affecting a newer owner.
- Size — Remove 35–85 lines of inference in Dart and glue, add 110–230 across 9–15 Rust/Dart files for binding, adapters and ID checks. Expect growth. No generated line estimate.
- Risk — High. FRB, native callbacks, mock and CLI adapter coordination. No network or persistence change. Pilot internal IDs before changing the bridge.
- Verification — Existing call lifecycle, parked callbacks, network race and video tests cover constituent flows. Add early callback before start returns, matched incoming plus outgoing, delayed A during B, room waiting before connected, cancel-before-binding and old targeted end. Assert app state and effects on both sides.
- Confidence — High on missing attribution, medium on benefit over a smaller event-only ID. Compare with an event-only prototype on early promotion.

### SYS-03: Room setup changes owners in the middle of publication

- Kind — over-engineering
- Evidence — `room/join.rs:64-211` registers controllers, does early setup, waits for readiness, publishes and acknowledges. `room/registry.rs:20-46,93-126,347-438` keeps pending cancellation independently of admission and uses two booleans to direct Drop. `room/controller.rs:85-116,144-201,603-665` has the other half, including synchronous input errors.
- Cost today — Three oneshots plus drop, shutdown and operation paths divide cleanup. b0d699a1 and b50a5edb made unpublished work reachable. 94c14142 moved setup to the caller to prevent a dropped join opening input. 3a8f4e2d retained cancelled shutdown joins. A blanket move of all setup into a spawned task would undo those protections.
- Proposal — Keep the potentially blocking device query and cancellation checkpoint on the caller. Change the borrowed guard to an owned `PendingRoom` containing members, registry, identity, slot lease and operation child. Pass it by value directly into the tracked controller future under the registration lock. It releases on drop until consumed by a successful publish. The controller alone opens input, captures early error, publishes, retires previous state and notifies members. Replace ready/publication/completion exchanges with one result sent after member notification or after cleanup on failure. On caller abandonment cancel the still-pending request via a scoped guard, disarmed at the defined publication/acceptance point. Keep the small pending registration reachable via end/shutdown, even when admission is revoked.
- Invariants to keep — Admission and a reachable cancellation handle must exist with the slot before any await. Preserve exact local generation separately from member hash. Decline stale handshakes on rejoin. Publish before reporting a synchronous stream error, never release another generation and never open input for a dropped pre-spawn caller. Cancellation after spawn must keep a registered join handle. Preserve existing error vs terminal notification behavior.
- Bug classes closed — Double release or forgotten cleanup across readiness/publication acknowledgement, conflicting caller and controller publication decisions. A blocking query still needs its cancellation checkpoint.
- Size — Remove 85–145 lines, add 65–125 in join, registry and controller. Based on the 80-line caller exchange plus controller acknowledgements and Drop flags. Keep admission and the shutdown registry.
- Risk — High timing risk, unchanged wire, storage and FRB. A small prototype should first move publication only.
- Verification — `room/registry.rs:471-728`, integration room/join_races and room/lifecycle. Add a cancellation matrix at registration, input callback, publication, member notify and cancelled shutdown followed by shutdown again. Assert no leaked input, one release and preserved early-error ordering.
- Confidence — Medium. Verify that cancelling between registration and first poll closes the new owned guard without acquiring an async lock.

### SYS-04: Video lifecycle delivery bypasses the handle’s event ordering and flush

- Kind — bug class
- Evidence — `video/call/mod.rs:38-51` allocates an unbounded queue and spawns a task per session, awaiting one callback at a time. `video/mod.rs:123-145,340-346,408-423` queues events synchronously. `call/controller/mod.rs:338-347` shuts video down before audio. `internal.rs:436-449` flushes only `FrontendEvents`. Compare `frontend_events.rs:280-379` and `media/statistics.rs:18-75,114-140`.
- Cost today — A parked first video callback delays all later video events on that task. A terminal event queued during teardown can be invoked after CallEnded or after shutdown’s event flush. A backlog is possible even though occupied source slots are bounded, since the slots can be reused. No live reproduction claimed. 6f3ff1d9 and 52ee9bbc protect owner progress and statistics order.
- Proposal — Move video notifications to the handle’s ordered invocation path. Give each session an event sink in place of the detached task. Reserve finite lifecycle delivery credits when admitting a video stream, enough for all its remaining phases including exactly one terminal. Reject new work before admission when credits are exhausted. Return credits on answer or definitive dispatcher loss. Explicitly specify invocation vs completion order. If completion order is required, use a per-stream serial lane and define its flush as handoff, with sequence checks at the consumer. Keep statistics on a latest-value path. Accept remains a cancellable decision and chat keeps byte/count accounting.
- Invariants to keep — No resource owner awaits the frontend. Do not cancel a terminal merely because the call ended. Reserve terminal capacity before creating the obligation. Preserve callback exception containment (SEC-048), charged chat release (SEC-049), and latest-generation statistics. Never let one stream block unrelated observations.
- Bug classes closed — Video delivery escaping the documented flush boundary, unbounded per-session backlog under repeated reuse, and detached forwarding tasks for idle sessions. No guarantee that Dart completes an asynchronous effect before another starts.
- Size — Remove 20–50 lines, add 65–145 in 5–8 files. Forwarder and sink edits are small, explicit budgets and ordering cost code.
- Risk — Medium to high. No wire or storage change. A new overload outcome or ID affects FRB. Native consumers may depend on serial completion. Check this before changing delivery.
- Verification — `video/call/tests.rs`, `video/tests.rs`, `media/statistics.rs:183-269`, `frontend_events.rs:425-497` and frontend/parked_callbacks. Add a parked video callback during teardown followed by repeated admission, another peer and shutdown. Assert bounded reservations, terminal count/order and that shutdown never waits for an answer.
- Confidence — High on the independent queue and flush gap, medium on changing the API contract.

### SYS-05: A direct dial’s running and deferred work lives in three collections

- Kind — redundancy
- Evidence — `runtime/manager/iteration.rs:77-83,174-185,213-267,316-326` maintains a set, an attempt map and a redial map from the same loop. `runtime/manager/mod.rs:110-169` and `runtime/intent.rs:380-436` additionally coordinate queue capacity, session gate, peer revision and runtime revision. They solve a different problem.
- Cost today — Every launch and completion updates multiple representations of worker presence. The manager is already single-threaded across these updates. ff310d41 allows a contact to be retired and re-added while a worker exits. d57c6e6e prevents queue capacity from being held through a switch.
- Proposal — Use one iteration-local `HashMap<PublicKey, RunningDial { attempt, queued_successor }>`. On matching worker completion remove its entry, complete the directory attempt and revalidate the latest successor before starting it. Pass a membership predicate to room scheduling. Keep the queue and scope checks. Separately consider a consuming `RecordedStart::submit` only if it conceals the gate/permit protocol behind one tested API.
- Invariants to keep — No simultaneous room and direct launch for the same peer. A same-ID start coalesces. A different current ID may wait behind a retiring worker. Queue identity distinguishes retries at the same revision. Directory availability still spans queued, worker and incoming attempts. Keep bounded handshake capacity and no capacity while waiting for a switch.
- Bug classes closed — Divergent worker membership and ID sets, redial detached from the retiring worker. No current wrong result demonstrated.
- Size — Remove 15–30 lines and add 16–35 in iteration and room_dials plus tests. Expect near neutral size. The value is one representable state.
- Risk — Low for the map alone, no wire, storage or FRB change.
- Verification — Existing room scheduler cases, contact_removal, manager_teardown and `runtime/intent.rs:699-760`. Add A retiring, B queued, B removed, C queued, completion of A and room reconcile. Assert only C launches. Check same revision retry under a saturated queue.
- Confidence — High. Check scheduler signatures before choosing a predicate vs a borrowed map.

### SYS-06: Admission exposes a result that installation cannot produce

- Kind — redundancy
- Evidence — `directory/candidates.rs:57-101` always inserts and returns Some, cancelling any older candidate and carrying the terminal marker only for the same predecessor. `directory/state.rs:58,365-393` constructs KeptExisting exclusively on None. `session/bootstrap.rs:317-333` tears down this supposedly rejected connection. CodeGraph on the registry and a repository search of Rust, CLI, tests, bindings, Dart and system tests found only the one production installer and its unit tests. No cfg or feature alternative in this private path.
- Cost today — The admission result requires a dead cleanup path and misleading optionality in tests. 990383da and d8dd0078 preserve the branch through extraction. This conclusion does not apply to conditional promotion.
- Proposal — Return a lease directly from `install_or_supersede`, always construct Deferred on this path, remove the unused result variant, match arm and test unwraps. Keep the rejected Stopped path and real predecessor checks.
- Invariants to keep — One candidate per peer, cancellation and completion of a superseded lease, predecessor-bound terminal transfer and exact candidate promotion. Preserve the effects in the installer unchanged.
- Bug classes closed — None.
- Size — Remove 29–47 lines, add 6–16 in three files, including test call sites. About 17 lines are the bootstrap arm and another 7 the optional match.
- Risk — Low. No public, wire, FRB or storage change.
- Verification — `directory/candidates.rs:241-417` covers supersession and stale resolution. Replace the final is_some check with an assertion on the new live lease and previous completion. Exercise simultaneous dial and candidate promotion.
- Confidence — High, source reachability only.

### SYS-07: Tests need threads to explore decisions that can be synchronous

- Kind — testability
- Evidence — `call/slot.rs:1252-1375` coordinates a real acquisition race. `directory/held_call.rs:237-284` tests concurrent ownership. `runtime/manager/iteration.rs:301-322` already passes time into scheduling decisions. `media/statistics.rs:183-269` uses controlled time.
- Cost today — Temporal policy, lock safety and delivery are exercised together. Every extra attachment or timeout dimension multiplies hard-to-force schedules. 9b22079a removed feature-gated hooks for a reason.
- Proposal — Factor just the production ownership decision into `apply(event, now)` returning a small domain-specific outcome, initially held-call resume/expiry. Enumerate possible orderings against that transition with local fixtures. Preserve real concurrent tests for atomicity and real transport tests for protocol and cancellation effects.
- Invariants to keep — No production test switches, fake internal services or sleeps as evidence. The production caller supplies monotonic time. Integration tests still assert a live second call and exactly one observed terminal.
- Bug classes closed — None by test structure alone. Deterministic detection of regressions in stale attachment, expiry and release policy.
- Size — Remove 0–25 lines, add 20–55 production lines if separate, plus 75–160 test lines in 2–4 files. Fold into SYS-01 when possible.
- Risk — Low. Internal, no protocol or storage impact.
- Verification — Mutate generation, deadline or attachment comparisons locally during implementation. Require at least one focused failing assertion per change, then restore and run real integration tests.
- Confidence — High for small synchronous transitions. A general effect framework has little evidence in its favor.

## Five flows, in causal order

1. **Outgoing direct call.** Starting a session records dial intent under the desired runtime. A ready iteration validates its queue and directory attempt before dispatch (`runtime/manager/mod.rs:110-169`). A public call checks cancellation, waits for readiness, stages input, then uses one directory turn to return busy, no session, wait with a subscribed view, match, or start (`internal.rs:227-306`). Session takes only its generation’s permit. Outgoing negotiation assigns a stable offer and deadline, sends Hello on the ordered writer and checks replies against the ID (`session/negotiation/outgoing.rs:286-459`). Media setup, slot activation and opening the command port precede the controller loop. On exit close ports, stop video then audio, decide terminal disposition and release before notifying.
2. **Incoming direct call through replacement.** Admission checks local contact or pending room authorization and binds the iteration. The lower-key client wins glare. A losing candidate parks behind a predecessor and can buffer a first message without starting negotiation (`directory/state.rs:365-431`, `session/bootstrap.rs:170-333`). Record initial receipt deadline. Match the direct slot, enforce prompt pause and ask once. If displaced, park an unanswered prompt for the same peer/offer/owner. A matching replacement adopts it. An accepted offer uses call-scoped consent on a different eligible session, possibly via AwaitingRedrive (`session/negotiation/incoming.rs:127-240,521-598`). Withdrawal, hang-up, expiry or removal ends that authority. A late old-session cleanup must not notify for the successor.
3. **Third room member.** Each endpoint must itself authorize the same membership. The third client waits for readiness, reserves a slot and exact pending membership, stages devices, registers the controller and publishes when ready (`room/join.rs:82-211`). Existing sessions are notified. Reconcile rearms live sessions and launches missing member dials, excluding direct work (`runtime/manager/iteration.rs:285-338`). Each peer independently validates hash and local generation, waits for publication, sends Join, awaits admission, finishes room replacement and rechecks active membership (`session/room_handshake.rs:36-100`). Controller adds per-connection output and shared input fanout. A departing leg can be replaced without ending the room or releasing a replacement connection’s resources.
4. **Profile switch.** Dart prepares a target snapshot, persists selection or disposes the preparation, then commits (`lib/controllers/profiles_controller.dart:459-497`). Rust takes the session gate and an exact switch lease. Commit refuses an unstarted manager, replaces desired identity plus contacts and waits for that revision (`runtime/intent.rs:575-638`). Old iteration cancels and drains. New endpoint setup sets current identity before preload and readiness publication (`runtime/manager/mod.rs:247-275`, `runtime/manager/iteration.rs:141-158`). Failed setup and supersession differ. Contact deletion uses peer retirement, leaving unrelated calls intact. Do not conflate desired, applied and displayed identity during failures.
5. **Shutdown.** Stop manager, cancel pending joins, await manager, join registered controllers, flush invocations (`internal.rs:436-449`). Within manager close starts, cancel iteration and room dials, revoke admission, emit Stopped, detach and signal sessions in one directory turn, tear them down, reset active room, join all workers even after error, then close/join directory, withdraw it and close endpoint (`runtime/manager/iteration.rs:125-133,345-382`). The directory must still answer cleanup during worker join. Terminal observations can still be awaiting frontend answers when shutdown returns.

## History and design causes

The 63 entries in `docs/solutions/runtime-errors/` are a subset of 87 files under `docs/solutions/`. I classified each of those 63 once by primary design pressure. Numbers below are 1-based positions in the sorted runtime-errors filenames at 614213e1. This is a reproducible coding of documents, not an incidence rate or a list of live defects.

| Primary pressure | Count | Positions |
| --- | ---: | --- |
| Session, offer, direct-call and attached resource lifetime | 28 | 1–3, 7–8, 17–18, 20–25, 28–29, 34–35, 37, 40, 49–50, 52–55, 57, 62–63 |
| Runtime, peer retirement, room lifecycle and scheduling | 12 | 6, 15, 26, 32, 38, 43–48, 59 |
| Observation progress and backlog | 4 | 19, 27, 33, 58 |
| Media worker and validation | 4 | 5, 30–31, 51 |
| App data, API limits and error handling | 6 | 14, 16, 36, 39, 41–42 |
| CLI, build and platform | 9 | 4, 9–13, 56, 60–61 |

Forty of 63 concern the first two categories under this grouping. Examples of contestable assignments include the web microphone as a call-owned resource and unanswered chat as backlog. Moving those between columns does not change the priority of explicit lifetimes.

- `docs/findings/2026-12-01-core-race-hunt/README.md:12-36,74-91` records 14 initially confirmed bugs plus nine suspects, with four suspects later confirmed and fixed. Four manager_dials/session_collision IDs share a publication-scope issue. Two call_negotiation IDs share a hang-up lifetime. Three room_controller IDs center on cancellable pending joins. Two protocol_transport IDs share chat availability. Count histories once per source.
- `docs/findings/2026-12-18-network-race-audit/README.md:28-49,54-81` records 19 root causes across 24 IDs, all confirmed findings fixed. The four callback surfaces have one progress invariant. Three directory starts share one turn boundary. Two session cases require offer identity and fixed deadlines. Runtime readiness, peer retirement and room dial success have distinct scopes. Facade aliases do not add causes.
- `docs/findings/2026-12-19-security-audit/README.md:7-70` distinguishes dispositions. The 55 numbered files omit SEC-040, explicitly rejected. The candidate ledger is broader. Acceptance replay (001/013/043), prompt pressure (033), handshake limits (032), stalled writes (041), dispatcher and chat lifetime (048/049), origin admission (050) and web microphone ownership (053/054) specify invariants to keep. They are not additional votes for the same change. No independent security testing.
- `docs/plans/2026-12-12-001-refactor-telepathy-core-actors-plan.md:244-246` reports production growth from 9,448 to 11,008 lines in its scope, +1,560. It also records testability gains. This historical count is incomparable to the full file inventory below. Measure future progress by writable owners per transition, await boundaries and cancellation paths as well as size.

## Six design questions

1. **Would one giant actor simplify the system?** No. Global exclusion is synchronous, network and devices can block, and the room can be live across several peer workers. Keep those boundaries. Make a synchronous machine responsible for direct-call policy.
2. **Does the directory task earn its cost?** Yes for atomic publication, availability subscriptions, collision decisions and drain. It cannot serialize accesses made through independent cloned registries. Consolidate decisions before considering a different synchronization primitive. A peer entry suffices for passive history and candidates. No task per saved contact.
3. **Can call, session and room collapse into one lifetime?** No. A session outlives calls, an accepted call may survive a session and a room owns many legs. A distinct global occupancy lease, per-call continuity, per-session transport and per-room controller are the minimal useful boundaries.
4. **Which tokens and IDs are essential?** Desired revision, ready queue identity, peer revision, attempt ID, transport UUID, candidate ID, call generation, wire offer ID, room generation, membership hash and video identity each reject a different stale operation. Use typed IDs at boundaries. Cancellation stops work, identity validates commits. Remove redundant storage, never conflate these identities.
5. **What should Flutter own?** User decisions, display state and persisted profile choice. Rust owns admission, deadlines, current ownership and terminal decisions. Pass binding and identity through events. Use latest-value delivery for levels, ordered events for transitions and replies only for actual decisions. Preserve platform-specific effects outside policy.
6. **What would a fresh design retain and how should this one get there?** Retain the endpoint supervisor, bounded writer, per-call port, collision rule, media adapters and independently joined room controller. Begin with SYS-06 and SYS-05 for bounded cleanup. Prototype SYS-07 with the accepted-call seam in SYS-01. Require fewer independent mutations before extending to prompts. Validate callback attribution and room publication separately. Do not bundle an actor rewrite, protocol migration and API change.

## Considered and rejected

- Replacing the gate and bounded queue with a single manager command would change when contacts become desired and whether a start queued through a switch can follow a new identity. Preload and failed setup occur outside the serve loop. The gate/permit dance protects an actual lock-order condition. Keep it until a replacement proves readiness, queue identity and cancellation.
- Deleting pending room admission, comparing room hash alone, or spawning device discovery before the caller checkpoint would break cold joins, same-member rejoin and cancellation during device lookup. Preserve the pending record through admission revocation.
- Awaiting every callback serially, dropping every unanswered event at teardown, or using a single latest-event watch would respectively stall progress, lose terminal state and overwrite discrete chat. Statistics legitimately coalesce.
- Removing the control writer because its channel is unbounded overlooks the explicit outstanding byte budget, progress deadline and simultaneous large bidirectional transfers (`session/control_writer.rs:1-85`). Keep the worker.
- Converting all concurrency tests to transition tables would stop checking atomic lock acquisition, real transport closure and device cleanup. Keep both levels. Avoid generic actor frameworks, protocol changes and blanket boxing.

## Cross-subsystem observations

A new generation should start wherever a decision becomes independently revocable. Test that the old owner cannot act after that boundary. The same rule applies to candidate promotion, media completion, UI reentry and worker exit. Recheck acceptance after awaits but avoid fictitious extra generations. Use completion evidence appropriate to each boundary. A posted observation, an answered callback, a written frame and a closed connection are four different outcomes. Keep wasm timers and web microphone staging, iOS audio-session setup and unsupported-video adapters behind the same ownership decisions.

## Good designs worth copying elsewhere

- The command port in `call/port.rs:1-50` associates bounded work and failure replies with a particular call.
- `directory/state.rs:365-431` checks current identity before a promotion or restoration can mutate the map.
- `runtime/manager/iteration.rs:345-382` keeps cleanup services alive while joining their clients, even after a join error.
- `room/join.rs:64-80` and `runtime/manager/mod.rs:84-93` retain handles until successful observation of completion. Cancelling the waiter does not detach the owner.
- `media/statistics.rs:18-75` expresses how a level is allowed to lose stale samples while preventing a prior generation from resetting a newer one.

## Coverage table

Paths relative to the worktree. Counts use newline bytes as in wc -l. Sample counts are binary newline bytes, with sizes 851, 2,444 and 91 bytes for H.264, HEVC and IVF. Inspected as data. Additional callers, tests, history and docs were consulted for specific facts and are outside this full-read inventory.

| File | Lines | Fully read |
| --- | ---: | --- |
| `rust/telepathy-core/src/internal.rs` | 739 | yes |
| `rust/telepathy-core/src/internal/call/chat.rs` | 223 | yes |
| `rust/telepathy-core/src/internal/call/controller/mod.rs` | 610 | yes |
| `rust/telepathy-core/src/internal/call/controller/tests.rs` | 482 | yes |
| `rust/telepathy-core/src/internal/call/mod.rs` | 7 | yes |
| `rust/telepathy-core/src/internal/call/port.rs` | 203 | yes |
| `rust/telepathy-core/src/internal/call/slot.rs` | 1,907 | yes |
| `rust/telepathy-core/src/internal/callbacks.rs` | 39 | yes |
| `rust/telepathy-core/src/internal/directory/availability.rs` | 182 | yes |
| `rust/telepathy-core/src/internal/directory/candidates.rs` | 417 | yes |
| `rust/telepathy-core/src/internal/directory/collision.rs` | 45 | yes |
| `rust/telepathy-core/src/internal/directory/continuity.rs` | 306 | yes |
| `rust/telepathy-core/src/internal/directory/held_call.rs` | 285 | yes |
| `rust/telepathy-core/src/internal/directory/mod.rs` | 732 | yes |
| `rust/telepathy-core/src/internal/directory/prompt_limit.rs` | 166 | yes |
| `rust/telepathy-core/src/internal/directory/prompts.rs` | 555 | yes |
| `rust/telepathy-core/src/internal/directory/state.rs` | 1,603 | yes |
| `rust/telepathy-core/src/internal/directory/tests.rs` | 393 | yes |
| `rust/telepathy-core/src/internal/error.rs` | 660 | yes |
| `rust/telepathy-core/src/internal/frontend_events.rs` | 497 | yes |
| `rust/telepathy-core/src/internal/media/audio.rs` | 506 | yes |
| `rust/telepathy-core/src/internal/media/call_audio.rs` | 182 | yes |
| `rust/telepathy-core/src/internal/media/connections.rs` | 584 | yes |
| `rust/telepathy-core/src/internal/media/controls.rs` | 333 | yes |
| `rust/telepathy-core/src/internal/media/mod.rs` | 67 | yes |
| `rust/telepathy-core/src/internal/media/statistics.rs` | 269 | yes |
| `rust/telepathy-core/src/internal/messages.rs` | 369 | yes |
| `rust/telepathy-core/src/internal/room/controller.rs` | 702 | yes |
| `rust/telepathy-core/src/internal/room/join.rs` | 284 | yes |
| `rust/telepathy-core/src/internal/room/mod.rs` | 109 | yes |
| `rust/telepathy-core/src/internal/room/registry.rs` | 729 | yes |
| `rust/telepathy-core/src/internal/runtime/endpoint/tests.rs` | 137 | yes |
| `rust/telepathy-core/src/internal/runtime/endpoint.rs` | 223 | yes |
| `rust/telepathy-core/src/internal/runtime/intent.rs` | 1,010 | yes |
| `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` | 384 | yes |
| `rust/telepathy-core/src/internal/runtime/manager/mod.rs` | 275 | yes |
| `rust/telepathy-core/src/internal/runtime/manager/tests.rs` | 181 | yes |
| `rust/telepathy-core/src/internal/runtime/mod.rs` | 85 | yes |
| `rust/telepathy-core/src/internal/runtime/peer_crypto/mod.rs` | 68 | yes |
| `rust/telepathy-core/src/internal/runtime/peer_crypto/tests.rs` | 202 | yes |
| `rust/telepathy-core/src/internal/runtime/retry.rs` | 37 | yes |
| `rust/telepathy-core/src/internal/runtime/room_dials.rs` | 526 | yes |
| `rust/telepathy-core/src/internal/session/bootstrap.rs` | 484 | yes |
| `rust/telepathy-core/src/internal/session/connect.rs` | 312 | yes |
| `rust/telepathy-core/src/internal/session/control_writer.rs` | 295 | yes |
| `rust/telepathy-core/src/internal/session/idle.rs` | 508 | yes |
| `rust/telepathy-core/src/internal/session/mod.rs` | 548 | yes |
| `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` | 653 | yes |
| `rust/telepathy-core/src/internal/session/negotiation/mod.rs` | 186 | yes |
| `rust/telepathy-core/src/internal/session/negotiation/outgoing.rs` | 583 | yes |
| `rust/telepathy-core/src/internal/session/room_handshake.rs` | 183 | yes |
| `rust/telepathy-core/src/internal/session/unexpected_messages.rs` | 31 | yes |
| `rust/telepathy-core/src/internal/video/call/mod.rs` | 591 | yes |
| `rust/telepathy-core/src/internal/video/call/tests.rs` | 686 | yes |
| `rust/telepathy-core/src/internal/video/mod.rs` | 682 | yes |
| `rust/telepathy-core/src/internal/video/platform/desktop_ffmpeg.rs` | 932 | yes |
| `rust/telepathy-core/src/internal/video/platform/mod.rs` | 785 | yes |
| `rust/telepathy-core/src/internal/video/platform/samples/probe.h264` | 0 | yes |
| `rust/telepathy-core/src/internal/video/platform/samples/probe.hevc` | 1 | yes |
| `rust/telepathy-core/src/internal/video/platform/samples/probe.ivf` | 1 | yes |
| `rust/telepathy-core/src/internal/video/platform/unsupported.rs` | 56 | yes |
| `rust/telepathy-core/src/internal/video/tests.rs` | 478 | yes |
| `rust/telepathy-core/src/internal/video/transport/mod.rs` | 261 | yes |
| `rust/telepathy-core/src/internal/video/transport/tests.rs` | 364 | yes |
| **64 files** | **25,933** | yes |
