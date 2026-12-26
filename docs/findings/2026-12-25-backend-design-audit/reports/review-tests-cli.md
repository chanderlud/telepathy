# Verification of phase1/tests-cli.md

Reviewer: independent, read-only. Audited commit 614213e1 at /home/coder/workspaces/telepathy-worktrees/backend-design-audit. Every cited line below was opened. Scratch analyzer and raw JSON are in phase2/scratch/ (classify3.py, endpoints.py, core_tests3.json, endpoints.json). No builds or test runs; the audited worktree was not modified.

Corrections to the document's own numbers appear as **measured** beside its claim.

## Part C first: the suite as it is

### Tests per module (exact, by `#[test]` / `#[tokio::test]` attributes)

| Module | Tests | Lines | Two or more real endpoints (approx.) |
| --- | ---: | ---: | ---: |
| call/accepted_offers.rs | 35 | 1147 | 31 |
| call/lifecycle.rs | 35 | 3681 | 26 |
| call/offer_protocol.rs | 15 | 1557 | 11 |
| call/negotiation_races.rs | 5 | 804 | 5 |
| call/public_start.rs | 4 | 768 | 4 |
| call/end_messages.rs | 7 (4 are plain `#[test]`) | 416 | 1 |
| room/lifecycle.rs | 37 | 4132 | 28 |
| room/join_races.rs | 6 | 845 | 6 (all single-client + gated host; no second peer) |
| session/lifecycle.rs | 10 | 1281 | 10 |
| session/stalled_peer.rs | 15 | 600 | 15 |
| session/admission.rs | 7 | 432 | 7 |
| session/trace_file.rs | 3 | 309 | 2 |
| session/peer_crypto.rs | 1 | 92 | 1 |
| chat.rs | 9 | 895 | 6 |
| media/audio_streams.rs | 17 | 785 | 14 (audio-test loopback pairs) |
| media/device_failures.rs | 12 | 1096 | 10 |
| media/ringtone.rs | 2 | 109 | 0 |
| media/video_sessions.rs | 1 | 137 | 1 |
| frontend/parked_callbacks.rs | 5 | 766 | 4 |
| frontend/stalled_frontend.rs | 4 | 542 | 4 |
| runtime/readiness.rs | 10 | 551 | 0 |
| runtime/manager_states.rs | 7 | 673 | 1 |
| runtime/identity_switch.rs | 2 | 322 | 1 |
| runtime/manager_teardown.rs | 1 | 515 | 1 |
| runtime/start_and_restart.rs | 3 | 194 | 0 |
| contact_removal.rs | 3 | 365 | 3 |
| common.rs + scripted_peer.rs + mod.rs files | 0 | 2860 | - |
| **Core total** | **256** (252 tokio, 4 plain) | **39,185** | **~170** |
| telepathy-cli (tests/ 12 + src/ 19) | 31 | 2,372 + src | subprocess |
| system-tests (test_scenarios 37, teardown 5, cli_process 12, browser 12, harness unit 34) | 100 | 12,500 | real namespaces |

Method for the endpoint column: regex over each test body for client constructors (`build_client*`, `TelepathyHandle::new`, module-local builders) plus peer constructors (`ScriptedCall::*`, `ScriptedContact::*`, `bind_*`, `scripted_*`, `setup_*`), then a hand check of the 35 residual zeros. **Measured: 167 tests (65%) bring up two or more real Iroh endpoints, 33 bring up three or more, about 75 use a single endpoint, and about 9 are pure (end_messages string formatting, ringtone files, `identity_switch_invariants`).** Error bound ±5 from helper delegation.

### How tests wait

No test uses a paused clock. 246 of 252 tokio tests are `flavor = "multi_thread"`, on which Tokio paused time is unavailable, so the document's "Tokio paused time for the small async timer layer" can only mean new `current_thread` tests, never a conversion of existing ones.

| Dominant wait style | Tests | Notes |
| --- | ---: | --- |
| Poll helper (`wait_for_*` in common.rs or module, 25-100 ms tick, 30-60 s deadline) | 73 | The default. `wait_for_room_join_count`, `wait_for_sessions`, `wait_for_slot_*`, `wait_for_connected` |
| Poll plus Notify gate or probe | 52 | Gates give a positive barrier; polls still surround it |
| Notify/`watch` only (gates, probes, `ManagerStateLog::wait_for_len`) | 20 | readiness.rs (6), manager_states.rs (6), audio_streams.rs (3) |
| Inline `while !cond { assert deadline; sleep(10-100ms) }` loop, no helper | ~35 call sites | 10, 20, 25, 50, 100 ms ticks; six different tick values for the same shape |
| Scripted-peer transport read as the synchronization (`read_scripted_control`, `next_offer`, `connection.closed()`) | 9 | The read is the subject under test, not a wait |
| Bare `sleep` / `sleep_until` as a barrier | 48 tests, 55 call sites | Inventory below |
| Pure (no network, no wait) | ~9 | |

`wait_for_log_line` call sites: **measured 60** (59 outside common.rs), document says 65. `call_slot()` 67 (doc 69), `session_id()` 73 (doc 73), `current_room_generation()` 41 (doc 42), `sleep(` 83 (doc 83). The log names waited on are transitions with no callback: `session_cleaned_up`, `session_collision_kept_new`, `session_collision_deferred_candidate`, `session_collision_candidate_promoted`, `held_call_ended`, `accepted_answer_transferred`, `parked_accept_transfer_expired`.

### Every real sleep or fixed timeout of one second or more, with its reason

Production constants that force these waits are all `const` and not configurable: `HELLO_TIMEOUT` 10 s, `OFFER_ANSWER_MARGIN` 2 s, `START_SESSION_RUNTIME_TIMEOUT` 30 s, `FIRST_PROMPT_PAUSE` 2 s, `ACCEPTANCE_WINDOW` 10 s.

**Waiting for a production deadline to elapse (the timer firing is the subject):**

| Site | Wait | Reason |
| --- | --- | --- |
| runtime/start_and_restart.rs:106 | 30 s + 2 s | `start_manager_and_wait` must refuse only after the 30 s readiness bound |
| call/offer_protocol.rs:335-430 | 5 s then ~12 s + 1.5 s | Re-driven offer keeps the caller's first deadline (session-2 fix) |
| call/offer_protocol.rs:595, 647 | 4 s each | Transferred / parked prompt keeps the callee's first deadline |
| call/offer_protocol.rs:859 | 11.5 s | Buffered offer's window passes while its candidate waits |
| call/offer_protocol.rs:1321 | 11 s | Caller's own deadline elapses with no answer |
| call/accepted_offers.rs:609 | 2 s | Prompt pause lifts (unit-tested arithmetic; this proves `declined()` is called at end_call) |
| call/accepted_offers.rs:783 | 10 s ×2 (loop) | Acceptance expires |
| call/accepted_offers.rs:823, 826 | 8 s, 10.1 s | Acceptance window edges |
| session/stalled_peer.rs:511, 564 | up to 17.5 s | Call ends once after the window |

**Quiet window proving an absence:**

| Site | Wait | Reason |
| --- | --- | --- |
| room/lifecycle.rs:1963 | 11 s | A rejected room negotiation must not wait for HelloAck and emit CallEnded |
| session/stalled_peer.rs:287 | 12.5 s | An unsent offer must not expire (Hello write blocked by a 4-byte window) |
| call/offer_protocol.rs:446 | 2 s | After `lose_session` |
| call/offer_protocol.rs:1092 | 3 s | Settle after session/2 refusal |
| call/lifecycle.rs:1414 | 2 s | No phantom second dial after a cancelled start |
| call/negotiation_races.rs:512 | 2.2 s | Prompt pause after a decline |
| session/lifecycle.rs:744 | 0.5 s | An incorrect Busy would round-trip |
| session/lifecycle.rs:988 | 1 s | Prompt cancel must not fire |
| room/lifecycle.rs:604, 3807, 3931 | 0.5 s each | No late promotion / obsolete dial / post-shutdown join |
| call/lifecycle.rs:1523, 2705 | 0.2 s, 0.75 s | Slot stays idle; losing session never reports Connected |
| call/public_start.rs (SYMPTOM_WINDOW) | 4 s ×4 tests | Stale prompt / stale permit never appears |
| contact_removal.rs (QUIET) | 2 s | No CallEnded after removing a bystander |

**Ordering settle before the next step:** room/lifecycle.rs:226 (50 ms), :3565 (300 ms), session/admission.rs:357 (1 s), call/public_start.rs:62 (`std::thread::sleep` 300 ms inside `park_workers`, deliberately blocking).

Sum of fixed sleeps of one second or more inside test bodies: **about 132 s** of pure sleeping across 20 tests, before poll-loop overhead.

System tests: 18 `asyncio.sleep` calls in test_scenarios.py (largest 12.0 s at :2305, 5.0 s at :1556 and :2609, 3.0 s at :1625 and :2107), 3 YAML `sleep:` steps, `COMMAND_BOUND_SECONDS` 10, `REPLY_BOUND_SECONDS` 5. **Only 3 tests request the `iteration_id` fixture and so run eight times** (test_scenarios.py:226, :386, :846); the document's "runs every collected test eight times" is wrong. `pytest.mark.flaky(reruns=2)` applies to all.

### Ten harness changes ranked by code or time removed

| # | Change | Lines | Time | Needs production change |
| --- | --- | --- | --- | --- |
| 1 | Delete the two pre-publication public_start reproductions and their hand-poll machinery (`park_workers`, `wait_for_workers`, `poll_once_parked`, `finish_polled`, `SYMPTOM_WINDOW`) | ~350 | 8 s + 2 tests' setup | No |
| 2 | Collapse `room_two_peers_join_emits_remote_room_join` and `room_two_peers_join_remains_stable_without_leave` into `two_client_room_join_connects_and_reports_join`; delete `room_reconnect_does_not_emit_stale_room_leave` (subsumed by `room_multiple_quick_reconnects`) | ~290 | ~5 s | No |
| 3 | One `CallbackSpec` builder replacing `recording_callbacks` (9 positional `Option`s) and the five module-local builders in negotiation_races, chat, manager_teardown, parked_callbacks, admission | 400-600 | small | No |
| 4 | One `Gate` type replacing `WaitingCallbackGate`, `ConnectedCallbackGate`, `CallEndedPark` (identical, common.rs:401-524), `ParkedStatusProbe`/`ManagerStoppedGate` (manager_teardown.rs:30-154), `CallbackPark` (parked_callbacks.rs:49-110) | ~200 | none | No |
| 5 | Replace the second protocol copy in call/lifecycle.rs:932-1022 with imports from scripted_peer.rs | ~90 | none | No |
| 6 | One `wait_until(pred, within, label)` replacing the ~35 inline poll loops and the four common.rs poll helpers that differ only in tick and deadline | ~140 | none | No |
| 7 | Delete Python duplicates: audio teardown (test_teardown_scenarios.py:131-178), duplicate-id (:418-439), one chat YAML, two parked-callback YAMLs | ~60 py + 300-430 yaml | 5 topology slots × 8 iterations where applicable | No |
| 8 | Make the 30 s readiness-timeout test a unit test over explicit `Instant`; keep one wiring test that only checks it waits | ~20 | 30 s | No (PromptLimits already takes `Instant`) |
| 9 | Replace log-line barriers with `SessionStatus`/`CallState` transcript waits where a callback exists; keep log waits only for the ~6 callback-less transitions | ~0 | none | No |
| 10 | Crate-internal injectable deadlines (`Timing` passed to `TelepathyHandle::new`, defaulting to today's constants; a production config, not a `cfg(test)` hook) | +40 | up to ~120 s across 15 tests | Yes |

Items 1-9 are test-only and together remove roughly 1,500-1,800 lines and about 45 s of fixed sleeping. Item 10 is the only change that reaches the remaining ~90 s of deadline waits; the document did not propose it.

## Part A: per-finding verification

### TEST-01: observation through private getters, log names and wall clock

Evidence check. internal.rs:182-202 shows the four observers exactly as described. accepted_offers.rs:285-327 polls `CallSlotState` and `session_id()`; join_races.rs:90-123 asserts `RoomCall` while `current_room_generation()` is `None`; room/lifecycle.rs:3094-3164 holds `Weak<SessionState>` to prove teardown. Log waits at accepted_offers.rs:568-579 and lifecycle.rs:699-713, 2884-2900 confirmed. The four slow tests confirmed (30 s, ~17 s, 11 s, 12.5 s). Counts are within 8% except `wait_for_log_line` (60, not 65).

Break the proposal. (a) Paused time: 246/252 tests are `multi_thread`; Tokio paused time needs `current_thread`. The proposal can only add new small `current_thread` tests beside the policy; it cannot convert the slow integration tests. The document should say so. (b) `join_races.rs:105-108` asserts a negative (no room published while the slot is `RoomCall`). No positive event can express "nothing published yet"; after TEST-04's one-turn publish that window closes, so the test goes with it. Until then the observer stays. (c) Log barriers: the ~7 log names waited on are transitions with no callback. A `SessionStatus` terminal callback could replace `session_cleaned_up`; the collision names need a new observation. The proposal is right but is a public-API addition, not a test cleanup.

Size. -700 to -1100 is plausible only with the ~35 inline poll loops and the 60 log waits collapsing; on its own (without TEST-02's `EventLog`) it is closer to -300.

Verdict: **confirmed with changes**. State that paused time applies only to new `current_thread` policy tests; add the injectable-deadline option for the integration tests that must observe a real timer; keep the four observers until TEST-04 closes the unpublished window.

### TEST-02: harness rebuilt per module

Evidence check. The four gated builders at common.rs:1211-1413 are byte-identical except which `Option` is `Some`; `recording_callbacks` takes 9 arguments (1614-1743). The three gates at 401-524 are the same 35 lines three times. Each module-local builder carries a comment saying it "Mirrors `recording_callbacks` in `common.rs`" (negotiation_races.rs:28, parked_callbacks.rs:73, manager_teardown.rs:32). `build_client*` invocations **measured 253** (doc 255). Pre-test fixture lines across the 14 modules with local helpers sum to **about 2,670**, more than the document's 1,800.

Break the proposal. Both Notify disciplines in use are already correct: the gates rely on `notify_one`'s stored permit; `SessionStatusProbe` uses `notify_waiters` with the `enable()` pattern because it has many waiters. Unifying on one `enabled-Notify` implementation is fine for the single-waiter gates but would lose multi-waiter semantics for `SessionStatusProbe` unless the `EventLog` keeps `notify_waiters`. The gated builders are invoked only 7 times in total versus 164 for plain `build_client`, so the four-way split buys nothing; a `CallbackSpec` struct with `Option` fields removes them.

Size. -700 to -1100 is plausible; item 3 plus item 4 in the ranking give 600-800.

Verdict: **confirmed**. Keep `notify_waiters` for the probe, or make `EventLog` support several waiters.

### TEST-03: networked tests repeat pure policy

Evidence check. prompt_limit.rs has four `#[test]`s over `Instant` (62-165). accepted_offers.rs:584-638 opens a scripted call and sleeps `FIRST_PROMPT_PAUSE`. The other cited sites exist as described.

Break the proposal. The integration prompt-pause test proves the directory calls `declined()` at end_call and not `lift()`; the unit test cannot see that. One real-path test per mechanism must stay, and it costs the real 2 s because the constant is not injectable. The document says this; it should also say the 2 s is unavoidable without item 10.

Verdict: **confirmed**.

### TEST-04: single ownership retires race families

Evidence check. public_start.rs:147-164 and 283-298 say the one-turn start makes directory-1 and directory-2 unreachable and that the tests "stay as end-to-end guards". The 4 s `SYMPTOM_WINDOW` and the `park_workers`/`poll_once_parked` machinery run in all four tests. The three bare `start_call.notify_one()` sites (room/lifecycle.rs:343, 1573, 1579) are deliberate negative tests with a comment: "a bare start notification ... the idle loop must discard".

Break the proposal. (a) directory-1's bug (stale permit after hang-up) is also caught by `race_audit_directory_start_matching_an_answered_prompt_places_no_call_after_hang_up` (C8, public_start.rs:628) and by the two bare-notify tests; directory-2's bug (a second start matched a provisional reservation) is caught by `call_simultaneous_dial_matches_pending_incoming_and_connects` (call/lifecycle.rs:508). Deleting the two reproductions is safe. (b) "This removes the six join_races reproductions" is overstated. The six tests are six interleavings: end_call during pre-publication (:57), dropped join before spawn (:366), shutdown during setup (:515), shutdown before spawn (:636), dropped join after spawn (:729), manager iteration change during setup (:784). A one-turn publish removes only the pre-publication window; the other four still need a gated audio host to hold the controller in setup and a drop/cancel assertion. They shrink, they do not become table rows. (c) The bare-notify tests verify the generation guard that fixed directory-1 (docs/findings/2026-12-18-network-race-audit/directory.md:31). Deleting them is correct only once a typed `StartPermit` makes a bare `Notify` unrepresentable; the stale-generation case must keep a test in the new shape.

Size. -900 to -1400 assumes all six join_races tests go; with four staying as shorter gated tests, -500 to -800 for the test side.

Verdict: **confirmed with changes**. Delete directory-1/2 now with their machinery; keep four join_races tests as drop/cancel tests; state the StartPermit precondition for the bare-notify deletions.

### TEST-05: same scenario at several levels

Each pair read; the bug each test catches and what would catch it after deletion:

| Pair | Bug caught | Surviving catcher | Verdict |
| --- | --- | --- | --- |
| `room_two_peers_join_emits_remote_room_join` (785) and `room_two_peers_join_remains_stable_without_leave` (865) vs `two_client_room_join_connects_and_reports_join` (1355) | Two peers join, each sees exactly one Join and no Leave | The 1355 test is a strict superset (adds slot, generation and Connected checks); the only difference in the other two is a 1 s vs 2 s quiet window | **confirmed**, delete two, -175 lines |
| `room_peer_disconnect_then_rejoin` (1043) and `room_reconnect_does_not_emit_stale_room_leave` (1243) | A reconnect emits one Leave, no stale second Leave | `room_multiple_quick_reconnects_do_not_emit_stale_room_leave` (1140) does two reconnects and asserts exactly 2 Leaves with the same sequence; the 1243 test (`>= 2` joins) is strictly weaker | **confirmed**, delete 1243, -110 lines; keep 1043 for the Leave-before-rejoin interleaving |
| Python audio teardown (test_teardown_scenarios.py:131-178) vs Rust `race_audit_cli_audio_test_blocks_end_call_and_shutdown` (commands.rs:33) | `audio_test` pinned the sequential loop so end_call/shutdown never ran (cli-1) | Rust `Cli::spawn` runs the real binary (harness.rs:30 `CARGO_BIN_EXE_telepathy-cli`); `audio_test_acks_dispatch_and_reports_completion` also waits for statistics first. The Python test drives only `alice`; the topology adds nothing | **confirmed**, delete |
| Python duplicate-id :418-439 vs :116-137 | A second send with an in-flight id overwrote the pending future (sys-2-2) | :116 asserts `pytest.raises(ValueError)` on the duplicate and that the first reply arrives; the second test's "both settle" is implied | **confirmed**, delete 418-439 |
| Malformed commands: Rust commands.rs:117-150 vs YAML + test_cli_process.py:354-377 | A malformed command was answered only by an `error` with `id: null` (cli-2-1) | The YAML test is the **only** exerciser of `expect_ack: {ok: false}` in ScenarioRunner (test_scenario.py has no failed-ack test). Rust covers the CLI; nothing else covers the runner's failed-ack path | **overstated as a duplicate**; keep it or add a test_scenario.py unit test for `_assert_subset` with `ok: false` |
| Three parked-callback YAMLs vs frontend/parked_callbacks.rs | Core owners must not wait on a parked frontend (session-3, call-video-1, call-video-2-1) | Core tests cover the invariant. Each YAML is the sole exerciser of one `StallKind` dispatch arm in callbacks.rs (CallEnded, MessageReceived, Statistics); the Gate mechanism itself has four unit tests in stalls.rs:304-400 | **confirmed with changes**: keep one YAML as the shutdown-while-stalled smoke; the two other arms are one-line dispatches |
| Bystander removal YAML vs contact_removal.rs:275-365 | Removing a contact outside the call must not end it (facade-1) | Core test covers `stop_session`; the CLI handler is one line (`runner.rs:455-459`); Rust CLI tests cover `remove_contact` command shape (commands.rs:176-181) | **confirmed** |
| stop_session during call: manager_states.rs:592-673 vs YAML | `stop_session` on an active call must emit CallEnded (state_lifecycle) | Core test; YAML adds the CLI `stop_session` command, covered by the Rust CLI malformed/alias tests for the command and by the core test for the behaviour | **confirmed** |
| Chat without call: chat.rs:46-131, 275-379 vs two YAMLs | (1) `send_chat` without a call blocked forever on a full channel; (2) stale chat flushed into the next call | **Two different bugs.** Both core tests stay. Both YAMLs end in the same `_assert_only_in_call_chat_delivered` (test_scenarios.py:2119, 2135); keep one for the CLI `SendChat` adapter | **confirmed with changes**: keep both core tests, one YAML |
| Simultaneous dial: session/lifecycle.rs:23-86, call/lifecycle.rs:508-590 vs YAML | Glare resolves to one session; a second start during pending incoming connects | Two core tests cover session and call layers; one YAML proves it through two processes | **confirmed**, one YAML can go |

Size. Confident deletions: ~290 (room) + ~110 (reconnect) + ~50 (Python) + ~160-430 (YAML and their Python drivers) = **-600 to -880**, not -800 to -1400.

Verdict: **confirmed with changes**. Correct the eight-iterations claim (3 tests, not all); keep the malformed YAML; keep both core chat tests; resize.

### TEST-06: scripted peer keeps a second wire protocol

Evidence check. scripted_peer.rs:1-13 states the mirror; `ScriptedControl` flattens `AudioHeader` into four fields and hardcodes tags 0-6, 8 and `GOODBYE_NONE = 3`; ALPN at :28. lifecycle.rs:932-1022 is a second copy with only `Hello` and `KeepAlive`. stalled_peer.rs:48-61 hand-writes a `NewerVideoEnvelope` with `revision: 2` that production cannot read. messages.rs:44-112 is the crate-private enum.

Break the proposal. **No golden byte vectors exist anywhere in `src/`**; every codec test in messages.rs:263-365 and idle.rs:499 is a round-trip (`write_to_vec` then `read_from_buffer`), which passes for any layout. Today the scripted-peer mirror is the only thing that notices an accidental field reorder or tag change: production would fail to decode what the mirror encodes. Sharing the codec removes that accidental protection and replaces it with nothing unless the golden vectors land **first**. The document lists the vectors under Verification as "mandatory"; they are the mechanism, not a check. Second, a shared codec cannot express the three hand-pinned encodings that test production against bytes production cannot produce: `NewerVideoEnvelope` (forward-compat), `SESSION_2_ALPN` (offer_protocol.rs:57, refusal test C16), and the malformed frames in accepted_offers.rs:1076-1087. Those must stay hand-written bytes. Third, a new crate is over-packaging: `ProtocolMessage::Video { envelope: VideoEnvelope }` and `VideoEnvelope` is `pub(crate)` (video/mod.rs:549), so making the message type public drags the envelope public; the scripted peer lives in the same crate's `tests/`. A `pub mod protocol` in telepathy-core exporting `ALPN`, `ProtocolMessage`, `AudioHeader`, `Attachment`, `GoodbyeReason`, `RejectReason` and a `encode`/`decode` pair is enough, and is an honest public surface: it is the wire contract.

What to share versus pin:
- Share (one definition, both sides): the enum and nested struct definitions, Speedy derives, ALPN constant for the current version, the `u64`-length framing helper.
- Pin separately as literal bytes in `src/internal/messages/tests.rs`: one golden frame per `ProtocolMessage` variant and per nested struct, plus the exact `AudioHeader` field order. These fail on any layout change and force an ALPN bump decision.
- Pin separately as hand-written bytes in the scripted peer: `NewerVideoEnvelope`, `SESSION_2_ALPN`, malformed-tag frames, truncated frames.

Size. lifecycle.rs:932-1022 → imports is -90 lines today with no production change. The rest is relocation.

Verdict: **confirmed with changes**. Golden vectors before sharing; keep three hand-pinned encodings; `pub mod protocol` instead of a crate.

### TEST-07: CLI repeats the native facade

Evidence check. native.rs has exactly 33 `pub` methods on `NativeTelepathy` (measured). `SharedTelepathy = Arc<RwLock<NativeTelepathy<..>>>` with the comment "Only start_manager needs the write half" (runner.rs:23-25). `spawn_event_forwarder` (203-225) only wraps `Event` in `OutputLine::Event`. `ListDevices` returns a hard-coded `supported: false` with a reason naming `NativeTelepathy` (586-589) although `native.rs:243-245` has `list_devices`; docs/CLI.md:150 documents the `supported:false` shape, so only the reason text is stale. The ten simple command arms (540-579) are 3-4 lines each.

Break the proposal. `ManagerHandle` holds a `tokio::sync::Mutex<Option<JoinHandle>>` (manager/mod.rs:37-39); `start` uses `get_mut()` only because it has `&mut self`. Taking `&self` and `.lock().await` is a three-line change, so the `Arc<RwLock>` really can go. The handle's `audio_test()` registers synchronously before returning its future (internal.rs:495-496, commit 20ae316b), so the CLI calling the handle directly keeps the end_call-after-request ordering. The `native` cargo feature must stay: `cfg(all(feature = "native", not(feature = "flutter")))` selects the task spawner at runtime/mod.rs:17,37 and room/mod.rs:79-82, as API-05 says. A declarative macro over the ten simple arms saves about 20 lines net, not 100.

Size. native.rs -190 to -230 confirmed (file is 364 lines; `NativeCallbacks` and `NativeStatisticsCallback` are the remaining ~110). CLI **-100 to -180 is overstated**: forwarder ~30, simple arms ~20 net, RwLock ~5, so ~55 gross before the +60-100 for the macro and schema table, which makes the CLI net-neutral to positive.

Verdict: **confirmed with changes**. Resize the CLI portion; note the feature gate stays; note the documented list_devices text changes.

### TEST-08: public Rust methods that exist for tests

Traced callers (rg across rust/, lib/, system-tests/, benches; codegraph for the handle):

| Item | Production callers | Test callers | FRB / Dart | Finding |
| --- | --- | --- | --- | --- | --- |
| `TelepathyHandle::call_slot()` | 0 | 67 | none | Confirmed test-only. Introduced by ee6dad41 as a *replacement* for a previously public `inner` field; acquisition was already made crate-private |
| `TelepathyHandle::session_id()` | 0 (the `video/*` hits are `VideoSessionIdentity::session_id`) | 73 | none (`sessionId` in Dart is `VideoSessionIdentity`) | Confirmed |
| `TelepathyHandle::session()` | 0 (`directory.session()` and `directories.session()` are `DirectorySet::session`) | via `session_id` and direct | none | Confirmed |
| `TelepathyHandle::current_room_generation()` | 0 | 41 | none | Confirmed |
| `CallSlotSnapshot` pub fields (slot.rs:62-66) | `snapshot()` is `pub` so integration tests can read it | many | none | Follows from `call_slot()` |
| `SessionState.start_call: Notify` (session/mod.rs:126-139) | 0 direct; production goes through `request_start_call` | 3 bare `notify_one()` sites, all deliberate negative tests of the generation guard | none | Public because `pub mod session`; would become `pub(crate)` with `session()` |
| `CallSlot::try_acquire` (slot.rs:822-834) | - | - | - | **Inside `#[cfg(test)] mod tests` (slot.rs:806-807)**; never compiled outside unit tests. Listing it under "public methods" is misleading; nothing to change |
| `TelepathyHandle::start_session` (internal.rs:214-219) | 0 (`native.rs:86` and `flutter.rs:93` use `try_start_session`; the CLI calls `NativeTelepathy::start_session`, which delegates to `try_start_session`) | **198** via `client.telepathy.start_session(...)` | none | "Remove or rename" needs the 198-call migration stated; CALL-08's "about 200" is right |
| `start_manager_and_wait` | 0 | 11 | none | Its doc comment presents it as a supported synchronous-readiness entry point; keeping it is a documented decision, as the document says |

Break the proposal. (a) The 3 bare-notify sites are not accidental invalid states; they are the regression tests for directory-1's generation guard. The proposal deletes them via `StartPermit`, which is correct, but only after that type exists. (b) join_races.rs:105-108 and room/lifecycle.rs:1553-1585 need `current_room_generation() == None` as a negative observation; no event can replace it until the unpublished window is gone (TEST-04). (c) Making `session()` `pub(crate)` cascades to `SessionState` (fine; it has one `pub fn id()`) and to `CallSlot::snapshot()`/`current()` (fine; only tests and crate use them). No public type escapes.

Size. -20 to -50 confirmed.

Verdict: **confirmed with changes**. Move `try_acquire` out of the list; state the 198-site `start_session` migration; sequence the bare-notify deletion after `StartPermit`.

## Part B: should NativeTelepathy be deleted?

Checked independently of CALL-08 and API-05.

- Users: `rg NativeTelepathy rust lib system-tests` gives only runner.rs:15,25,95 and runner/tests.rs:8,18. The feature is enabled only by telepathy-cli/Cargo.toml (`features = ["native"]`, `default-features = false`). Confirmed CLI-only.
- What it adds over `TelepathyHandle<NativeCallbacks, H>`: `Result<_, String>` instead of `Result<_, Error>` (`.map_err(|e| e.to_string())`, which the CLI can do itself and already does for `set_output_volume` etc.), `new()` with the default host, and `audio_test()` as `impl Future + use<H>`. It does **not** hide the four observation methods from the CLI in any enforced way; they are on the handle the CLI would hold, which is harmless for production code.
- The `native` feature selects the task spawner (`cfg(all(feature = "native", not(feature = "flutter")))` at runtime/mod.rs:17,37 and room/mod.rs:79-82) and gates four `#[cfg(all(test, feature = "native"))]` test modules. **The feature must stay**; only the struct goes. `NativeCallbacks`, `NativeStatisticsCallback` and `NativeAcceptCall` stay in native.rs (or move to a `callbacks_native.rs`) under the same gate.
- `start_manager(&mut self)` → `&self`: `ManagerHandle::start` can `self.task.lock().await` (tokio Mutex). `join()` already does. Three-line change. This is the only public Rust signature change on the handle, and FRB's `flutter.rs` calls `start_manager` on a `&mut` it already holds, so the binding is unaffected.
- Invariants preserved: `audio_test` registers before returning (handle does it at internal.rs:495-496); prompt cancellation and statistics adapter live in `NativeCallbacks`, untouched; `list_devices` documented shape stays, reason text changes.
- External Rust consumers of `NativeTelepathy`: unknown, as both documents say. The crate is versioned 2.10.0 with `crate-type = ["cdylib", "staticlib", "rlib"]`; an rlib consumer could depend on it. A minor-version deprecation (`#[deprecated]` for one release) costs 2 lines and removes the guess.

Verdict: **confirmed**. Delete the struct, keep the feature and the callback adapters, make `start_manager` take `&self`, deprecate before removal.

## Verdict table

| Finding | Verdict | Required changes |
| --- | --- | --- |
| TEST-01 | confirmed with changes | Paused time only for new current_thread tests; add injectable deadlines for integration timer tests; negative observations keep observers until TEST-04 |
| TEST-02 | confirmed | `EventLog` must keep `notify_waiters` for the probe; gated builders collapse into a `CallbackSpec` |
| TEST-03 | confirmed | One real-path test per mechanism stays; say the 2 s pause is unavoidable without injectable deadlines |
| TEST-04 | confirmed with changes | Delete directory-1/2 with machinery; four of six join_races tests stay as shorter gated tests; bare-notify deletion after `StartPermit` |
| TEST-05 | confirmed with changes | "Eight times" applies to 3 tests; keep the malformed YAML (sole failed-ack exerciser); keep both core chat tests; resize to -600..-880 |
| TEST-06 | confirmed with changes | Golden vectors before sharing; keep three hand-pinned encodings; `pub mod protocol` instead of a crate; lifecycle.rs copy → imports now |
| TEST-07 | confirmed with changes | CLI savings are ~55 gross, not 100-180; feature gate stays; list_devices reason text changes |
| TEST-08 | confirmed with changes | `try_acquire` is `#[cfg(test)]`, drop it from the list; state 198-site `start_session` migration; sequence after `StartPermit` |
| NativeTelepathy deletion | confirmed | Keep `native` feature; keep callbacks; deprecate one release |

## Summary

The document's evidence is accurate: every cited line says what it claims, and the occurrence counts are within 8% (one, `wait_for_log_line`, is 60 not 65). Its proposals are sound in direction and overstated in two places.

The suite is 256 core tests, 65% of which bring up two or more real Iroh endpoints. No test uses a paused clock and 246 of 252 are `multi_thread`, so the document's paused-time idea can only add new `current_thread` policy tests. About 132 s of fixed sleeping of one second or more sits in 20 tests that wait for production deadlines which are `const` and not injectable; the document does not propose making them injectable, and without that most of the time stays. Its eight-iterations claim is wrong: only 3 system tests request `iteration_id`.

TEST-05's redundancy calls hold for the three basic room tests (two are byte-identical to a superset), the two reconnect tests (one is subsumed by the multiple-reconnect test), the Python audio-teardown and duplicate-id tests, and one of two chat YAMLs. The malformed-command YAML is not a duplicate: it is the only test of ScenarioRunner's `expect_ack: {ok: false}`. The two core chat tests cover two different bugs and both stay. Confident deletions total 600-880 lines, not 800-1,400.

TEST-06 needs the most correction. No golden byte vectors exist today; all codec tests are round-trips. The scripted-peer mirror is currently the only detector of an accidental wire change, so sharing the codec before pinning bytes would remove that protection. The three hand-written encodings (newer video envelope, session/2 ALPN, malformed frames) must stay hand-written. A new crate is unnecessary; `pub mod protocol` in telepathy-core suffices.

NativeTelepathy can go. The CLI is its only user, the handle's `audio_test` registers synchronously so the ordering invariant survives, and `start_manager` can take `&self` through the existing tokio Mutex. The `native` feature must stay because it selects the task spawner. The four observation methods have zero production callers and no FRB or Dart presence; the three bare `notify_one` sites are deliberate regression tests for the directory-1 guard and go only once a typed `StartPermit` exists.

Not checked: whether any external crate depends on `NativeTelepathy`; runtime behaviour of any proposed change.
