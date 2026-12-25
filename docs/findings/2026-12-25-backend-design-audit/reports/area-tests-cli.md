# TEST: core integration, CLI and system tests

Audited commit 614213e1. Evidence paths are relative to rust/telepathy-core/tests/core_integration_test/ for core integration tests, rust/telepathy-core/src/ for core production files, rust/telepathy-cli/ for CLI files and system-tests/ for system tests. Full paths are used where shorthand would be ambiguous. Estimates are per finding and overlap heavily, especially TEST-01, TEST-03, TEST-04 and TEST-08. They must not be summed. This was a static audit. I did not build or run the suites.

## How the subsystem works now

The core integration binary runs each test against real TelepathyHandle instances over an in-process Iroh relay. A process-wide Once starts that relay, and a shared MemoryLookup resolves every test and scripted endpoint. ClientHarness owns the handle, a SessionStatusProbe and an is_active flag. RecordingCoreCallbacks owns optional closures for every frontend callback. Call states live in Arc<Mutex<Vec<_>>> transcripts. PendingAcceptProbe uses counters and Notify. Several audio gates use Mutex plus Condvar because AudioHost is synchronous. FrontendEvents remains the production observation dispatcher, fed by an unbounded queue and polled independently of resource owners.

The mutable backend state the tests inspect is more distributed. CallSlot has a standard mutex and release Notify. A directory actor owns current sessions and receives boxed closures on a bounded MPSC with oneshot replies. RoomRegistry, offer continuity stores and runtime intent have their own locks. SessionState exposes a start Notify and a generation atomic. Tests read those states directly through call_slot, session, session_id and current_room_generation. Where those views cannot identify an internal transition, a process-global log capture supplies string markers such as accepted_answer_transferred and session_cleaned_up. Most waits poll every 10-100 ms. Negative assertions use quiet windows.

A second test peer is either another full client or a scripted Iroh endpoint. scripted_peer.rs mirrors the crate-private Speedy ProtocolMessage layout and provides framed send/receive streams. Tests control when those streams are read, so a small QUIC receive window can stall the production writer. call/accepted_offers.rs, call/offer_protocol.rs, chat.rs, session/stalled_peer.rs and session/trace_file.rs each add another fixture around these streams. call/lifecycle.rs separately repeats a smaller copy of the protocol and endpoint setup.

The CLI wraps NativeTelepathy in Arc<RwLock>, needed only because start_manager takes &mut self. Hub owns contacts behind an async RwLock, pending prompts behind an async Mutex, detached joins behind a standard Mutex and a chat-output Semaphore. Callbacks emit Event into one unbounded channel. A forwarder turns Event into OutputLine::Event on a second unbounded channel. One OS thread reads stdin, a dispatcher answers control commands, the sequential command loop executes ordinary commands, a writer task prints NDJSON, and a JoinSet tracks audio tests. The core still owns its manager, sessions, call controllers and frontend dispatcher.

The Python CliProcess owns the subprocess, pidfd, stdin/stdout/stderr transports, pending request futures and an event queue. EOF fails pending sends and is followed by an event sentinel. ScenarioRunner interprets YAML sends, concurrent sends, event expectations, restarts, variable capture and timed absence checks. TopologyManager owns namespaces, veths, forwarding rules and netem state. Browser tests reuse CliProcess for the native peer and drive the real Flutter app through Playwright.

Core tests usually shut every client down explicitly. Some use TwoClientShutdownGuard to prevent a secondary lifecycle panic. CLI shutdown releases stalls on interrupt, aborts audio tests, retries backend shutdown, stops the dispatcher, drains the event forwarder and finishes the writer. Python terminate closes stdin, sends SIGTERM if needed, awaits both readers and uses a pidfd SIGKILL fallback. Topology teardown removes forwarding state, links and namespaces. These are important invariants, not scaffolding to discard.

## Findings

### TEST-01: Tests observe call and session policy through private getters, log names and wall-clock waits
- Kind: testability, API shape
- Evidence: TelepathyHandle exposes call_slot, session, session_id and current_room_generation (rust/telepathy-core/src/internal.rs:182-202). Global caller searches found no production callers for these handle methods, but call/accepted_offers.rs:285-327 polls CallSlotState and session replacement, room/join_races.rs:90-123 inspects an unpublished RoomCall and generation, and room/lifecycle.rs:3094-3164 holds Arc<SessionState> weak references to prove teardown. Tests also wait for internal log names at call/accepted_offers.rs:568-579, call/lifecycle.rs:699-713 and call/lifecycle.rs:2884-2900. runtime/start_and_restart.rs:105-137 waits 30 seconds for the readiness timeout, call/offer_protocol.rs:335-427 measures a caller deadline in real time, room/lifecycle.rs:1961-1965 sleeps 11 seconds after rejection, and session/stalled_peer.rs:276-304 waits 12.5 seconds before asserting an unsent offer remains open.
- Cost today: the assigned core suite has 65 wait_for_log_line call occurrences, 69 call_slot() occurrences, 73 session_id() occurrences, 42 current_room_generation() occurrences and 83 sleep() occurrences. Those counts include helper definitions, but show the dominant observation style. Tests change when private phase names or log fields change. Quiet windows still prove only that a symptom did not arrive in time. nextest retries every test four times (rust/.config/nextest.toml:1-3), while the system suite defaults to eight iterations and two reruns (system-tests/conftest.py:38-41,87-93,130-146), multiplying the cost of slow observations.
- Proposal: implement CALL-02, CALL-03 and CALL-04 as one Calls owner with a CallId, typed phases and one end(id, EndReason) transition. Give crate-local tests a transition function over explicit state, operation and now. Return effects that tests can assert without a network. For public behavior, carry CallId in call events and add meaningful SessionObservation::Published(SessionId) and room join outcomes instead of exposing internal maps. A Published observation is distinct from transport Connected, which can precede candidate promotion. Use explicit Instant at policy boundaries and Tokio paused time for the small async timer layer. Keep log capture for diagnostics and security tests such as session/trace_file.rs, not as the only state barrier. Once tests no longer need them, make the four handle observation methods pub(crate).
- Invariants to keep: generation-checked ownership, release before terminal notification, no stale event applied to a later call, deterministic connection collision resolution, no resource owner awaiting a frontend, bounded peer-created queues and no peer payloads in traces. Public event additions need a compatibility decision for Dart and NDJSON consumers.
- Bug classes closed: tests passing because a log name matched while user-visible state was wrong, missed wakeups hidden by polling, and races whose coverage depends on a symptom arriving within an arbitrary quiet window.
- Size: tests -700 to -1100, +200 to +350. Production work is principally CALL-02 through CALL-05 and SESS-01, SESS-05 and SESS-07 and is not counted here.
- Risk: high if CallId or richer observations change FRB and NDJSON, medium if the first change is only internal and crate-local. Wire and storage compatibility need not change.
- Verification: call/accepted_offers.rs, call/offer_protocol.rs, call/public_start.rs, room/join_races.rs and runtime/start_and_restart.rs become transition tables. Keep representative network tests for event order, candidate promotion, last-writer flush and actual timer behavior. Gap: Flutter callback delivery itself remains untested, as CALL-05 notes.
- Confidence: high on the observation costs and available replacements, medium on the exact public observation shape. A Dart/CLI consumer review would settle the compatibility design.

### TEST-02: The integration harness is rebuilt in nearly every module
- Kind: over-engineering, redundancy, testability
- Evidence: common.rs has four client constructors with largely repeated bodies at 1157-1204 and 1211-1413, plus a nine-argument recording_callbacks at 1613-1743. call/negotiation_races.rs:27-83 duplicates the builder because accept handles need another control point. chat.rs:136-260 adds ChatProbe and another client builder. runtime/manager_teardown.rs:30-241 explicitly copies SessionStatusProbe and adds another gated builder. frontend/parked_callbacks.rs:49-176 adds CallbackPark and another builder. session/admission.rs:37-83 defines a separate Client. WaitingCallbackGate, ConnectedCallbackGate and CallEndedPark repeat one shape at common.rs:401-524. runtime/manager_states.rs:30-73, runtime/manager_teardown.rs:114-154 and room/join_races.rs:162-227 repeat it again. The suite has 255 build_client* invocations across 252 tokio tests. Script fixtures appear at call/accepted_offers.rs:70-374, call/offer_protocol.rs:126-188,503-585,686-756, chat.rs:651-752, session/stalled_peer.rs:63-149 and session/trace_file.rs:47-139. call/lifecycle.rs:932-1022 duplicates the lower-level scripted peer itself. cli/test_audio.rs:54-99 repeats common.rs:238-304 sequenced audio.
- Cost today: common.rs is 2401 lines and scripted_peer.rs another 402. Module-local fixture implementations account for roughly 1800 more lines, not counting repeated setup inside individual tests. Different gate implementations make the same lost-wakeup discipline harder to review. Custom builders drift in lifecycle assertions and callback behavior. TwoClientShutdownGuard and ParkedChatCall::drop duplicate cleanup, while exact lifecycle Drop assertions can obscure the original failure.
- Proposal: create one test-support harness with a small set of APIs. TestNetwork owns relay configuration and address lookup. ClientBuilder takes identity, contacts, audio host and CallbackSpec, then starts a ready manager. CallbackSpec holds accept behavior, lifecycle and per-callback gates or hooks. EventLog<T> provides snapshot and wait_after(index, predicate, deadline) with one correct enabled-Notify implementation. AsyncGate and BlockingGate share entered counts and release state and expose wait_entered, wait and release. PeerPair and RoomGroup provide connect_sessions, start_call, accept_next, join_room and shutdown. ScriptedEndpoint and ScriptedSession provide dial, accept, send, next, expect, replace and a configurable unread window. A scenario owner releases every gate before shutting down all clients. Move sequenced/capturing audio into telepathy-audio's existing mock support for both core and CLI tests.
- Invariants to keep: production paths run through TelepathyHandle, mocks stay at frontend, audio and transport boundaries, scripted peers speak the real protocol, and positive synchronization uses observable transitions. Cleanup must release gates before joining workers and must not hide the first assertion failure.
- Bug classes closed: missed Notify registration, cleanup deadlocks and secondary panics, divergent callback defaults and ad-hoc protocol fixture behavior.
- Size: tests -700 to -1100, +250 to +400 in a shared harness, touching roughly 15-20 files. No production API change is required.
- Risk: low. This is test-only restructuring. Preserve the module-specific tests while migrating them in small groups.
- Verification: compare each converted scenario's existing assertions. Add harness tests for a notification arriving between predicate check and await, gate release during shutdown and transcript baselines. Mutation-check one missed release and one lost wake per gate family.
- Confidence: high on duplication and the replacement API, medium on the line range until one large module is converted.

### TEST-03: Networked tests repeat policy decisions that can be pure functions
- Kind: testability, redundancy
- Evidence: PromptLimits already accepts explicit time and has direct tests for every pause rule (rust/telepathy-core/src/internal/directory/prompt_limit.rs:62-165), yet call/accepted_offers.rs:584-638 opens a real session and sleeps to retest those rules. SESS-03 identifies separate incoming and crossed-offer validation paths. That policy is exercised through full clients in call/lifecycle.rs:508-590, call/accepted_offers.rs:995-1027 and room/lifecycle.rs:3182-3260. SESS-04's buffered-frame policy requires candidate networks and log barriers in call/offer_protocol.rs:763-892 and 1216-1361. Chat limit tests each establish a scripted call at chat.rs:761-855, although the assertions concern message validation. Video admission and capabilities use a two-peer call at media/video_sessions.rs:17-137. Room member limits build managers at room/lifecycle.rs:4073-4132. The audio-test busy response uses two clients at call/end_messages.rs:15-92. Nonfatal audio diagnostics repeat connected calls at media/audio_streams.rs:581-785.
- Cost today: decision tables inherit endpoint setup, session stabilization, audio devices, callback transcripts and shutdown. The same policy gets different coverage depending on which negotiation loop a test reaches. Bugs in validation can be hidden by transport timing, and simple boundary cases consume full peer fixtures.
- Proposal: extract pure OfferBook operations for receive, accept, withdraw, redrive and expiry; decide_crossing(local_intent, remote_intent, key_order) as SESS-03 specifies; a ControlReader decision over bounded buffered frames as SESS-04 specifies; ChatLimits::validate for text, names, count and encoded size; AdmissionPolicy for contacts and room members; RoomPlan::validate and reconcile decisions; VideoAdmission for call/session and capability state; and AudioStreamError::is_terminal for diagnostic classes. Put boundary matrices beside those functions. Keep one real-path test per mechanism to prove the executor uses the pure decision and the wire shape remains correct. For example, retain chat.rs:858-895 at every limit, one crossed-offer scripted session and one deferred candidate promotion.
- Invariants to keep: session/3 semantics, deterministic key ordering, original offer deadlines and IDs, contact privacy between identities, exact chat security limits, one call owner, and real I/O for codec, flow-control and teardown behavior.
- Bug classes closed: incoming and outgoing negotiation applying different rules, unreachable boundary cases and encoding or validation drift between layers.
- Size: tests -600 to -1000, +200 to +350. Production extraction adds roughly 150 to 300 lines unless it also consolidates the duplicate negotiation paths identified in SESS-03 and SESS-04.
- Risk: medium. These are internal refactors with no required FRB, storage or wire changes. Extract without changing behavior before deleting networked duplicates.
- Verification: prompt-limit unit tests already provide the model. Use call/offer_protocol.rs:205-295 for stale answer correlation, call/accepted_offers.rs:584-638 for pauses, chat.rs:761-895 for limits and media/video_sessions.rs for admission. Gaps include crossed incompatible room hashes and buffered Hello followed by a terminal frame, which should become table rows.
- Confidence: high for the named cases. This does not imply every two-endpoint test is redundant. Crypto negotiation, duplex flow control, last-message flush and full-stack media still need real peers.

### TEST-04: Single ownership and typed operations would eliminate whole race-test families
- Kind: bug class, testability, over-engineering
- Evidence: call/public_start.rs:147-164 and 283-298 explicitly say the one-turn start already makes the first two reproduced interleavings impossible, but the tests still block two runtime workers, hand-poll futures and use four-second symptom windows through line 768. Room tests inject start_call.notify_one directly at room/lifecycle.rs:343 and 1573-1579, then watch for ghost dials. Six join_races tests at lines 57,366,515,636,729 and 784 build gated audio hosts to detect unpublished room ownership. runtime/manager_teardown.rs:415-515 can stage a stale dial only by parking Connecting. Candidate and buffer tests assert internal log paths to distinguish predecessor states.
- Cost today: race reproduction remains after its state has become unreachable. These tests are long, timing-sensitive and coupled to implementation details. They also legitimize public mutation such as bare Notify injection. Some are probabilistic even after extensive gating, for example call/accepted_offers.rs:1120-1146 repeats a crossed setup ten times.
- Proposal: make several coordinated changes and delete or move the corresponding tests. Delete the first two public_start reproductions now because their provisional window is already gone. Then use a typed single-use StartPermit carrying CallId, consumed once and never stored as a bare Notify. This retires the other two public_start reproductions, repeated_start_call_same_outgoing_does_not_queue_stale_permit at call/lifecycle.rs:1333-1440 and the bare-notify room scenarios. Binding end_call(id) to a per-call command channel also retires the stale-permit reproductions at call/negotiation_races.rs:181-314 and 435-545 and replaces the system double-hang-up offset sweep at test_scenarios.py:1842-1858 with an idempotence table. Use CallLease for rooms, audio tests and identity switches, and keep unpublished joins inside CallKind before any await. This removes the six join_races reproductions and replaces them with small drop/cancel tests. Let one PendingOffer own its prompt answer across sessions as SESS-01 specifies, moving parked-prompt cases to directory transition tests. Emit Connecting and Starting without waiting as CALL-05 proposes, and hold transport with NetworkConfig or an endpoint/connector barrier for the remaining glare tests. Store one candidate in the published peer entry as SESS-05 specifies and use one ControlReader as SESS-04 specifies. room_replacement_map_mismatch_tears_down_deferred_predecessor at room/lifecycle.rs:2987-3179 and the buffered-frame cases then become actor and reader tables.
- Invariants to keep: cancellation before the start turn is inert, cancellation after it ends the owned call, stale owners cannot release newer calls, held calls survive valid replacement, callback invocation order is stable, candidate cancellation always wakes waits and iteration cancellation is checked independently of frontend delivery. Do not remove the per-iteration cancellation protections recorded in manager_dials.md when removing callback waits.
- Bug classes closed: stale start or hang-up permits, unpublished owners without a teardown handle, prompt answers with no listener, predecessor-map mismatch and read-ahead frames bypassing a phase's reader.
- Size: tests -900 to -1400, +150 to +350. The production changes are shared with CALL-01 through CALL-07 and SESS-01 through SESS-08 and are not counted here.
- Risk: high because these are coordinated lifecycle changes. Wire compatibility is mostly unchanged. Public CallId and keyed prompt changes affect FRB and CLI consumers. Removing emit_and_wait is a behavior change for slow frontends.
- Verification: retain one public start/cancel/hang-up integration, one dropped join, one held-call replacement, one deferred candidate and one restart-during-dial test. runtime/manager_teardown.rs needs a new transport barrier rather than deletion. Glare tests that currently park Connecting need the same replacement barrier. Pure tables must include same-peer reacquisition and cancelled replacement cases.
- Confidence: high for public_start and unpublished join simplification, medium for the candidate and prompt migration breadth. Current comments already prove the first two public_start races are unreachable.

### TEST-05: The same scenario is covered at several levels without a new assertion
- Kind: redundancy, testability
- Evidence: malformed commands are checked by Rust CLI tests at cli/tests/cli_integration_test/commands.rs:117-150 and again through ScenarioRunner and cli_malformed_command_answered.yaml at system-tests/tests/test_cli_process.py:354-377. Audio-test dispatch and shutdown repeat at cli/tests/cli_integration_test/commands.rs:33-91, shutdown.rs:44-61 and system-tests/tests/test_teardown_scenarios.py:131-178, while core audio registration already has focused tests at media/audio_streams.rs:193-237. Parked statistics, chat and terminal callbacks have core reproductions throughout frontend/parked_callbacks.rs and matching YAML scenarios. stop_session during an active call is covered at runtime/manager_states.rs:592-673 and call_stop_session_during_active_call.yaml. Bystander removal is covered at contact_removal.rs:275-365 and system-tests/tests/test_teardown_scenarios.py:103-129. Chat without a call is covered at chat.rs:46-131 and 275-379 and again by two system scenarios and their transcript assertions at test_scenarios.py:2112-2135. Simultaneous session/call setup is covered at session/lifecycle.rs:23-86 and call/lifecycle.rs:508-590 and by the simultaneous YAML scenarios. Duplicate pending request IDs have two Python tests at test_cli_process.py:116-137 and 418-439. Within core alone, room_two_peers_join_emits_remote_room_join, room_two_peers_join_remains_stable_without_leave and two_client_room_join_connects_and_reports_join repeat one fixture at room/lifecycle.rs:784-862,865-952,1355-1477. room_peer_disconnect_then_rejoin and room_reconnect_does_not_emit_stale_room_leave similarly overlap at 1042-1137 and 1243-1352.
- Cost today: duplicated scenarios multiply process startup, relay setup and quiet windows. The default system configuration runs every collected test eight times and reruns failures, so retaining a regression at every layer has a disproportionate CI cost. In-core duplicates also obscure which assertion is unique.
- Proposal: keep a fast policy or owner test for every decision, one core integration test for each composition boundary, and process tests only for adapter behavior. Keep the Rust malformed-command matrix and one ScenarioRunner ack-correlation test. Keep core audio registration tests and Rust CLI audio dispatch/SIGINT tests, then remove the Python duplicate. Keep core frontend nonblocking-owner tests and only one CLI stalled-callback smoke for NDJSON and shutdown. Collapse the three basic two-peer room tests and the two reconnect tests. Retain one chat-without-call core rejection and one CLI no-stale-delivery scenario. Remove simultaneous duplicates after selecting one core integration path. System tests should emphasize what core integration cannot provide, including real namespaces and netem, process crash/restart, large meshes, discovery and audio transport. Browser cases stay because they assert Flutter behavior, real microphone ownership and browser error handling.
- Invariants to keep: every regression has one test that would fail if its bug returned, JSON and callback adapters retain focused contract coverage, and at least one clean full-stack direct call, room mesh and shutdown remains.
- Bug classes closed: none directly. The benefit is less maintenance and fewer slow retries hiding a missing unique assertion.
- Size: -800 to -1400 across core, YAML and Python, plus reduced repeated CI work. No production change.
- Risk: low to medium. Each deletion needs an assertion-level mapping, not just matching finding IDs. The malformed scenario and parked-callback smoke validate different adapter seams and should not both be removed.
- Verification: run the surviving focused Rust and process suites and one full system pass. Check coverage for CLI-specific request IDs, stdout EOF, prompt cancellation, shutdown and thread budget separately from backend policy.
- Confidence: high on the named duplicates and the internal room overlap, medium on the total line range pending the deletion map.

### TEST-06: The scripted peer maintains a second wire protocol
- Kind: redundancy, bug class, testability
- Evidence: scripted_peer.rs:1-13 explicitly mirrors ProtocolMessage and reproduces tags, fields and codecs at 27-122 and 124-277. Production defines the crate-private enum and its nested wire layout at rust/telepathy-core/src/internal/messages.rs:44-112. call/accepted_offers.rs:39-49 duplicates reason tags and protocol constants. call/lifecycle.rs:932-1022 defines another ScriptedControl, endpoint builder, framing and tag reader. session/stalled_peer.rs:48-61 defines a separate newer video envelope and tag. Production session ALPN is independently defined at rust/telepathy-core/src/internal.rs:77 and scripted_peer.rs:28.
- Cost today: a protocol change can update production while leaving a scripted peer encoding the old layout. Such a test can prove compatibility with its own mirror rather than with the backend. Duplicated tags and endpoint configuration also make every new scripted scenario pay a setup cost and complicate review of session/3 compatibility.
- Proposal: extract a small telepathy-protocol crate containing the session ALPN, wire messages, AudioHeader, Attachment, reason enums and length-delimited codec helpers. Production and integration tests both use it. ScriptedControl becomes the actual message type or a thin constructor alias, not a second layout. Keep the high-level ScriptedPeer and its explicit read control. Export only wire contracts, not CallSlot, session ownership or other core internals. Add golden byte vectors for every variant and nested structure, including the unknown-version envelope behavior.
- Invariants to keep: session/3 tags and field order, session/2 refusal, payload privacy in Debug and logs, maximum frame limits and forward-compatible unknown-body handling. The protocol crate must not become a route for exposing test-only production hooks.
- Bug classes closed: test/production encoding drift and incorrect scripted malformed or compatibility cases.
- Size: tests -150 to -250. Production moves roughly the same number of lines and adds about 20 to 60 for crate boundaries and re-exports. This is primarily relocation, with a small possible increase.
- Risk: medium because accidental encoding changes are wire-breaking. Golden vectors and session/2 refusal tests are mandatory. No FRB or storage change is needed.
- Verification: messages.rs tests, all scripted call/chat/session tests, the offer protocol's session/2 case and trace/security tests. Compare every golden frame with the previous implementation.
- Confidence: high on duplication and value, medium on whether a separate crate or moving selected protocol tests into the core crate is the better packaging boundary.

### TEST-07: The CLI repeats the native facade, callback forwarding and command schema
- Kind: over-engineering, redundancy, API shape
- Evidence: native.rs forwards 33 methods to TelepathyHandle (rust/telepathy-core/src/native.rs:54-247), and its only repository users are the CLI and its tests. cli/runner.rs:23-25 wraps that facade in RwLock solely for start_manager. Callbacks send Event through event_tx at callbacks.rs:13-24, then spawn_event_forwarder only wraps it in OutputLine::Event at runner.rs:203-225. commands.rs lists every command, while runner.rs:410-596 repeats each variant in a large match. Simple examples include SetMuted, SetDenoise and SetInputDevice at 540-579. Python repeats unit command names at harness/process.py:13-21 and normalization logic at 415-442. The handwritten CLI also returns a hard-coded NativeTelepathy does not currently expose list device APIs at runner.rs:586-589 even though that exact facade method exists at native.rs:243-245 and docs/CLI.md intentionally preserves the current unsupported response.
- Cost today: adding or changing an API touches TelepathyHandle, native.rs, the Flutter mirror, Command and the command match, with Python normalization and docs needing coordinated updates. The extra forwarder adds a task, channel, stop signal and teardown path without transforming data. The list_devices result illustrates facade drift, whether the output is intentional compatibility or stale text.
- Proposal: adopt CALL-08. Let the CLI use TelepathyHandle<NativeCallbacks, H> directly, retain NativeCallbacks as the native callback adapter, and make start_manager take &self so Arc<RwLock> disappears. Have callbacks emit OutputLine directly into the writer's channel and remove spawn_event_forwarder. Declare simple forwarding commands once in a local declarative macro that generates Command variants, is_control and dispatch arms. Keep custom branches for identity, contacts, prompts, chat, detached joins, audio capture and test stalls. Expose a CommandSpec table for schema generation and use it to generate Python protocol helpers, eliminating _UNIT_COMMANDS. Keep unit args:{} accepted as docs/CLI.md already allows. Preserve the documented list_devices response if it is intentional, but encode that as an explicit protocol decision with a test rather than an outdated explanation.
- Invariants to keep: NDJSON schemas and request correlation, sequential ordinary commands, immediate control commands, detached audio/join outcomes, contact uniqueness, chat output backpressure and ordered stdout drain on exit. NativeCallbacks must retain prompt cancellation and statistics behavior.
- Bug classes closed: native/CLI method drift and teardown bugs introduced by an additional forwarding task. A single schema also prevents protocol normalization drift.
- Size: native.rs -190 to -230, CLI -100 to -180 with 60 to 100 lines added for the macro and schema table, Python -10 to -30. The event-forwarder removal is included in the CLI range. External API removal savings overlap CALL-08.
- Risk: medium. NDJSON can remain compatible, but removing public NativeTelepathy may affect an unknown external Rust consumer. start_manager's receiver type is a public API change. No Flutter wire change is required.
- Verification: CLI unit and process tests, malformed command cases, runner/tests.rs chat backpressure, runtime thread budget, SIGINT/shutdown tests and Python process EOF tests. Add golden command schema and one test for each simple forwarding arm.
- Confidence: high on the duplicated paths and event-channel simplification, medium on macro savings and external NativeTelepathy usage.

### TEST-08: Public Rust methods let tests manufacture states and notifications production cannot produce
- Kind: API shape, testability
- Evidence: call_slot(), session_id(), session() and current_room_generation() are public on TelepathyHandle at internal.rs:182-202, with only test callers found by rg and CodeGraph. CallSlotSnapshot exposes state, peer and generation publicly at internal/call/slot.rs:62-66. SessionState exposes pub start_call: Notify at internal/session/mod.rs:126-139, while production uses request_start_call at 310-315. Only room/lifecycle.rs:343 and 1573-1579 call start_call.notify_one directly. TelepathyHandle::start_session at internal.rs:214-219 only logs an error, and its production facade callers use try_start_session instead. CallSlot's try_acquire is pub(crate) and test-only at internal/call/slot.rs:822-834, while try_transition is private and test-only at 837-848.
- Cost today: tests can enter invalid RoomCall/peer combinations, inject stale notifications and assert private generations that users never observe. That locks implementation details into the public Rust surface and makes ownership refactors breaking changes. It also hides weaker tests that verify a mechanism rather than a supported behavior.
- Proposal: after TEST-01 and TEST-04 migrate those tests, reduce the four handle observation methods and CallSlot implementation types to pub(crate). Replace start_call with a private typed StartPermit and delete the three injection scenarios. Remove start_session or rename it to describe its error-swallowing behavior if test convenience still justifies it. Keep start_manager_and_wait only if synchronous readiness is a supported external use case, since it is a legitimate behavior rather than a test hook. Do not add a parallel test-only observation API. Pure owner tests can live beside the crate-private policy, with a smaller external integration suite using public behavior.
- Invariants to keep: no invalid call state can be constructed through public fields, real start operations carry exact ownership, and external compatibility is decided deliberately for telepathy-core as a Rust library. FRB and NDJSON behavior need not change.
- Bug classes closed: tests preserving impossible states and stale notification mechanisms after production has eliminated them.
- Size: production -20 to -50. Test migration is counted in TEST-01 through TEST-04 and must not be added again.
- Risk: medium because these are public Rust methods despite having no in-repository production callers. No wire or storage impact. FRB changes are unnecessary if bindings do not expose these methods.
- Verification: rg and CodeGraph across native, Flutter, CLI, benches and every cfg target, followed by native, flutter and wasm builds. Confirm generated bindings do not mention the methods before changing visibility.
- Confidence: high on current-repository callers, low on unknown external consumers. That uncertainty should be recorded in the migration notes.

## Considered and rejected

- Replace the YAML DSL wholesale with Python. The DSL already has useful variable capture, concurrent sends and tested absence baselines, and test_scenarios.py already has reusable Python helpers for more complex cases. First remove duplicate scenarios and add better observations. A rewrite would add migration risk without fixing timing or ownership.
- Generate every CLI command through a procedural macro. About half the commands have custom contact lookup, base64, detached-task or protocol behavior. A local declarative macro for simple forwarding is enough. A proc-macro crate would cost more infrastructure than it saves.
- Make ProtocolMessage pub only so integration tests can import it. That exposes the whole core's internal protocol surface solely for tests. Use a focused protocol crate or crate-local protocol tests instead.
- Move every race test into pure functions. QUIC glare, flow-control stalls, last-writer flush, crypto negotiation and real audio require integration coverage. Keep one real-path case for each mechanism.
- Delete all log assertions. session/trace_file.rs checks privacy and bounded logging, which are product behavior. Remove logs used as state barriers, not logs being tested as output.
- Remove all quiet windows and global retries immediately. A late network symptom has no deterministic finite bound. Replace windows after positive convergence where possible, and use recorded flake outcomes to tighten retries once the deterministic rewrites are proven.
- Drop real browser scenarios as another duplicate layer. They verify Dart callback behavior, browser microphone ownership, worklet errors and user-visible state that native core tests cannot see.
- Treat test-only stalls as production simplification targets without replacement. The stalls model real frontend and device delays and have caught races. Remove or reshape them only when transport, clock and ownership changes provide equivalent controls.

## Cross-subsystem observations

- TEST-01, TEST-04 and TEST-08 should share CALL-02's Calls owner, CALL-04's CallId and SESS-08's typed StartPermit. Implementing separate observation, lease and permit models would repeat the current fragmentation.
- SESS-01's PendingOffer is also the right boundary for Flutter and CLI prompts. A keyed answer removes the CLI's independent pending-prompt lifecycle guesswork and gives tests an actual correlation ID.
- CALL-05 requires a test migration, not a blanket deletion. Connecting and Starting currently provide barriers for glare and readiness tests. Add connector/endpoint barriers before removing emit_and_wait.
- CALL-03's EndReason makes many end_messages string tests unnecessary at integration level. Keep one rendering table and a smaller set of remote/local emission tests. CALL-06 removes error variants that call/end_messages.rs:282-345 currently keeps alive.
- CALL-07 and SESS-02 are prerequisites for deleting unpublished join and held-call race families safely. Preserve exact-generation release and the held-call re-drive window.
- CALL-08 unlocks most of TEST-07. The Flutter mirror remains necessary for FRB, while the CLI can use the core handle directly.
- System browser microphone tests complement CALL-07 and CALL-02 because the web input lives in call ownership. They should be part of verification, not dismissed as duplicate call scenarios.

## Good designs worth copying elsewhere

- PromptLimits accepts Instant and has a compact direct matrix at directory/prompt_limit.rs:62-165. Offer, readiness and room deadline policy should follow that pattern.
- call/accepted_offers.rs uses a scripted peer against the real core, allowing invalid or unusual wire sequences without adding production test hooks. Generalize this approach rather than adding more facade methods.
- CallPort creates fresh bounded queues per call and closes them before teardown. It is the model for making stale chat impossible by construction.
- setup_parked_prompt_glare at call/lifecycle.rs:3138-3234 is reused by several tests and shows how much local setup can be consolidated before moving it into the shared harness.
- call/public_start.rs documents when a design change made the old race impossible. Other regression suites should record the same retirement decision rather than preserving unreachable setup indefinitely.
- CliProcess rejects duplicate pending IDs, fails pending sends at EOF, drains trailing stdout and uses pidfd for safe kill. Those invariants should survive any CLI protocol or harness simplification.
- namespace_runner's _ProbeStep table pairs capability operations with cleanup, and TopologyManager retains live state for failure capture. This is useful ownership design for test infrastructure.
- Browser WebApp waits on accessible UI and actual media-track state. It demonstrates observation of externally meaningful behavior rather than internal backend snapshots.

## Coverage

All 105 assigned files were read in full, 39,529 lines total. Core integration modules were read in file order. Supporting production sources, docs/CONCEPTS.md, relevant docs/solutions and findings, the completed session.md and call.md reports, rg/CodeGraph caller traces and git history were used to check the proposals. No tests or builds were run and the audited worktree was not modified.

| File | Lines | Fully read |
| --- | ---: | :---: |
| rust/.config/nextest.toml | 20 | yes |
| rust/Cargo.toml | 11 | yes |
| rust/telepathy-cli/Cargo.toml | 20 | yes |
| rust/telepathy-cli/README.md | 23 | yes |
| rust/telepathy-cli/src/callbacks.rs | 170 | yes |
| rust/telepathy-cli/src/commands.rs | 186 | yes |
| rust/telepathy-cli/src/events.rs | 151 | yes |
| rust/telepathy-cli/src/main.rs | 485 | yes |
| rust/telepathy-cli/src/output.rs | 48 | yes |
| rust/telepathy-cli/src/runner.rs | 644 | yes |
| rust/telepathy-cli/src/runner/tests.rs | 105 | yes |
| rust/telepathy-cli/src/stalls.rs | 403 | yes |
| rust/telepathy-cli/src/test_audio.rs | 129 | yes |
| rust/telepathy-cli/tests/cli_integration_test/commands.rs | 184 | yes |
| rust/telepathy-cli/tests/cli_integration_test/harness.rs | 297 | yes |
| rust/telepathy-cli/tests/cli_integration_test/main.rs | 7 | yes |
| rust/telepathy-cli/tests/cli_integration_test/runtime_threads.rs | 111 | yes |
| rust/telepathy-cli/tests/cli_integration_test/shutdown.rs | 95 | yes |
| rust/telepathy-core/tests/core_integration_test/call/accepted_offers.rs | 1147 | yes |
| rust/telepathy-core/tests/core_integration_test/call/end_messages.rs | 416 | yes |
| rust/telepathy-core/tests/core_integration_test/call/lifecycle.rs | 3681 | yes |
| rust/telepathy-core/tests/core_integration_test/call/mod.rs | 6 | yes |
| rust/telepathy-core/tests/core_integration_test/call/negotiation_races.rs | 804 | yes |
| rust/telepathy-core/tests/core_integration_test/call/offer_protocol.rs | 1557 | yes |
| rust/telepathy-core/tests/core_integration_test/call/public_start.rs | 768 | yes |
| rust/telepathy-core/tests/core_integration_test/chat.rs | 895 | yes |
| rust/telepathy-core/tests/core_integration_test/common.rs | 2401 | yes |
| rust/telepathy-core/tests/core_integration_test/contact_removal.rs | 365 | yes |
| rust/telepathy-core/tests/core_integration_test/frontend/mod.rs | 2 | yes |
| rust/telepathy-core/tests/core_integration_test/frontend/parked_callbacks.rs | 766 | yes |
| rust/telepathy-core/tests/core_integration_test/frontend/stalled_frontend.rs | 542 | yes |
| rust/telepathy-core/tests/core_integration_test/main.rs | 35 | yes |
| rust/telepathy-core/tests/core_integration_test/media/audio_streams.rs | 785 | yes |
| rust/telepathy-core/tests/core_integration_test/media/device_failures.rs | 1096 | yes |
| rust/telepathy-core/tests/core_integration_test/media/mod.rs | 5 | yes |
| rust/telepathy-core/tests/core_integration_test/media/ringtone.rs | 109 | yes |
| rust/telepathy-core/tests/core_integration_test/media/video_sessions.rs | 137 | yes |
| rust/telepathy-core/tests/core_integration_test/room/join_races.rs | 845 | yes |
| rust/telepathy-core/tests/core_integration_test/room/lifecycle.rs | 4132 | yes |
| rust/telepathy-core/tests/core_integration_test/room/mod.rs | 2 | yes |
| rust/telepathy-core/tests/core_integration_test/runtime/identity_switch.rs | 322 | yes |
| rust/telepathy-core/tests/core_integration_test/runtime/manager_states.rs | 673 | yes |
| rust/telepathy-core/tests/core_integration_test/runtime/manager_teardown.rs | 515 | yes |
| rust/telepathy-core/tests/core_integration_test/runtime/mod.rs | 5 | yes |
| rust/telepathy-core/tests/core_integration_test/runtime/readiness.rs | 551 | yes |
| rust/telepathy-core/tests/core_integration_test/runtime/start_and_restart.rs | 194 | yes |
| rust/telepathy-core/tests/core_integration_test/scripted_peer.rs | 402 | yes |
| rust/telepathy-core/tests/core_integration_test/session/admission.rs | 432 | yes |
| rust/telepathy-core/tests/core_integration_test/session/lifecycle.rs | 1281 | yes |
| rust/telepathy-core/tests/core_integration_test/session/mod.rs | 5 | yes |
| rust/telepathy-core/tests/core_integration_test/session/peer_crypto.rs | 92 | yes |
| rust/telepathy-core/tests/core_integration_test/session/stalled_peer.rs | 600 | yes |
| rust/telepathy-core/tests/core_integration_test/session/trace_file.rs | 309 | yes |
| system-tests/browser/conftest.py | 275 | yes |
| system-tests/browser/peers.py | 105 | yes |
| system-tests/browser/run.sh | 50 | yes |
| system-tests/browser/test_browser_calls.py | 300 | yes |
| system-tests/browser/web_app.py | 261 | yes |
| system-tests/build.sh | 11 | yes |
| system-tests/capture-discovery-logs.sh | 12 | yes |
| system-tests/conftest.py | 459 | yes |
| system-tests/docker-compose.yml | 15 | yes |
| system-tests/down.sh | 7 | yes |
| system-tests/harness/__init__.py | 10 | yes |
| system-tests/harness/discovery.py | 76 | yes |
| system-tests/harness/namespace_runner.py | 524 | yes |
| system-tests/harness/process.py | 442 | yes |
| system-tests/harness/scenario.py | 302 | yes |
| system-tests/harness/topology.py | 415 | yes |
| system-tests/relay/gen-certs.sh | 9 | yes |
| system-tests/run-in-user-namespace.sh | 160 | yes |
| system-tests/run-privileged.sh | 88 | yes |
| system-tests/scenarios/call_controller_not_pinned_by_parked_chat_delivery.yaml | 144 | yes |
| system-tests/scenarios/call_end_while_ringing_then_call.yaml | 147 | yes |
| system-tests/scenarios/call_hello_ack_timeout.yaml | 87 | yes |
| system-tests/scenarios/call_repeated_without_restart.yaml | 60 | yes |
| system-tests/scenarios/call_simultaneous_dial.yaml | 97 | yes |
| system-tests/scenarios/call_stop_session_during_active_call.yaml | 196 | yes |
| system-tests/scenarios/call_survives_removing_bystander_contact.yaml | 127 | yes |
| system-tests/scenarios/call_teardown_not_pinned_by_parked_statistics_post.yaml | 135 | yes |
| system-tests/scenarios/call_timeout_then_room_join.yaml | 141 | yes |
| system-tests/scenarios/caller_cancel_during_glare_then_room.yaml | 112 | yes |
| system-tests/scenarios/chat_without_call_does_not_block.yaml | 223 | yes |
| system-tests/scenarios/chat_without_call_not_flushed_into_call.yaml | 160 | yes |
| system-tests/scenarios/cli_malformed_command_answered.yaml | 23 | yes |
| system-tests/scenarios/room_four_mixed_contacts.yaml | 108 | yes |
| system-tests/scenarios/room_three_all_contacts.yaml | 103 | yes |
| system-tests/scenarios/session_one_sided_contact.yaml | 67 | yes |
| system-tests/scenarios/session_simultaneous_dial.yaml | 75 | yes |
| system-tests/scenarios/session_simultaneous_dial_then_call.yaml | 90 | yes |
| system-tests/scenarios/shutdown_acked_while_call_ended_callback_is_parked.yaml | 128 | yes |
| system-tests/scenarios/smoke_ready.yaml | 8 | yes |
| system-tests/scenarios/smoke_session.yaml | 45 | yes |
| system-tests/tests/__init__.py | 1 | yes |
| system-tests/tests/test_cli_process.py | 448 | yes |
| system-tests/tests/test_discovery.py | 62 | yes |
| system-tests/tests/test_namespace_runner.py | 528 | yes |
| system-tests/tests/test_normalization.py | 36 | yes |
| system-tests/tests/test_ordering.py | 50 | yes |
| system-tests/tests/test_scenario.py | 89 | yes |
| system-tests/tests/test_scenarios.py | 2883 | yes |
| system-tests/tests/test_teardown_scenarios.py | 195 | yes |
| system-tests/tests/test_topology.py | 425 | yes |
| system-tests/up.sh | 13 | yes |
| system-tests/wait-for-discovery.py | 36 | yes |
