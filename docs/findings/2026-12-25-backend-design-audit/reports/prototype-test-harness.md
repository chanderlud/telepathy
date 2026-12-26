# Backend test-harness prototype

## Scope and outcome

Base `614213e1`. Five local commits on the detached prototype worktree implement items 1–4 and the test-only readiness part of item 5. The production timing experiment was reverted. The commits contain no production changes. No pushes or PRs were made.

| Item | Commit | Added | Removed | Core tests before → after | Judgement |
| --- | --- | ---: | ---: | ---: | --- |
| 1. Fixed protocol bytes | `ae180a57` | 313 | 2 | 256 → 256, plus 252 → 255 lib tests | Merge. The fixtures caught a deliberate wire-layout mutation. |
| 2. Client builder and callback spec | `70b2b940` | 329 | 381 | 256 → 256 | Merge with item 3. Construction is centralized, although the standalone net saving is only 52 lines. |
| 3. Gate and event log | `faa72c23` | 815 | 1,051 | 256 → 257 | Promising, but hold for failure triage and split the mechanical transcript migration for review. The check-to-wait regression passes. |
| 4. Room scenario consolidation | `1b27baaf` | 0 | 281 | 257 → 254 | Merge. Each deleted scenario has a surviving mutation catcher. |
| 5. Deadline control | `48f467eb` | 15 | 4 | 254 → 254 | Merge only the readiness conversion. The remaining deadline work is incomplete. |

Combined numstat is 1,452 added and 1,699 removed lines across 26 files, a net reduction of 247 lines. Patches are in proto-harness. Raw logs and mutation patches are in evidence.

## Measurement method

All commands used `cargo nextest` with `--retries 0`. Each benchmark set contains three sequential runs in one process on the shared machine. Values below are shell wall seconds, including any incremental compilation. The baseline core run also includes the cold build. Load averages are one-minute values captured immediately before each run. Other agents were building and testing on the host, so failed runs and load are retained in the data.

| Benchmark | Before | After | Load before → after |
| --- | --- | --- | --- |
| Baseline core | 142.937 cold, 56.381, 56.512 | — | 12.14, 12.45, 14.05 |
| Item 1 lib | 54.516 cold, 3.955, 3.938 | 17.512, 3.815, 3.801 | 19.77, 17.74, 17.74 → 4.23, 3.56, 3.36 |
| Item 1 core | 142.937 cold, 56.381, 56.512 | 63.782, 56.568, 44.270 failed | 12.14, 12.45, 14.05 → 4.22, 5.30, 23.70 |
| Item 2 core | 63.782, 56.568, 44.270 failed | 72.203, 56.825, 56.651 | 4.22, 5.30, 23.70 → 7.22, 12.83, 16.34 |
| Item 3 core | 72.203, 56.825, 56.651 | 56.310, 57.459 failed, 56.905 | 7.22, 12.83, 16.34 → 12.34, 16.99, 12.53 |
| Item 4 core | 56.310, 57.459 failed, 56.905 | 29.235 failed, 94.767 three timeouts, 55.635 | 12.34, 16.99, 12.53 → 42.49, 48.65, 56.98 |

Warm full-suite elapsed time stayed near 55–57 seconds when the run passed. The data does not support a suite-wide speedup claim. A separate three-run suite set for item 5 was not completed. Its targeted result appears below.

## Item 1. Protocol fixtures

Three lib tests pin every `ProtocolMessage` variant, `AudioHeader`, `Attachment`, `VideoEnvelope`, `VideoMediaDescriptor`, and all four `VideoMessage` bodies using independent byte literals. Encoding must equal the literal, and decoded values are checked field by field. A future revision-two video envelope preserves its unknown body and session scoping. The existing hand-pinned session/2 bidirectional refusal test remains in the core suite.

Swapping `codec_enabled` and `vbr` in the production `AudioHeader` caused two tests to fail. Both reported encoded `[0, 1]` where the literal required `[1, 0]`. Production was restored immediately. Evidence is item1-field-order-mutation.log.

The lib suite passed 255 tests with two skipped in each final run. The third core run failed `unanswered_accept_prompt_expires_with_caller_offer_window`, which passed alone in 10.799 seconds. This run remains in the timing table.

## Item 2. Builder consolidation

`ClientBuilder` owns network, harness, and manager startup. `CallbackSpec` replaces nine positional callback arguments and supplies accept, lifecycle, gate, session, manager, chat, and statistics hooks. Copied builders in negotiation races, chat, parked callbacks, and manager teardown now delegate to it.

The measured net reduction is 52 lines, far below the audit's estimated 400–600 for this slice. Its value is a single construction contract and less setup drift. All three core runs passed 256 tests.

## Item 3. Gate and event log

One `Gate` supports counted async and blocking waits. Domain wrappers remain for arming and audio-specific failure metadata. `EventLog<T>` retains mutex-backed snapshots and adds notification-aware `push` and `wait_after`. Shared room, call-state, chat, and manager-state waits use it instead of polling.

The regression test injects the matching event from inside the predicate after the snapshot check. It passes and proves the enabled notification is consumed. All callback writes use `EventLog::push`.

A full run exposed a separate callback-order assumption in `repeated_readiness_waits_follow_identity_changes_without_duplicate_starts`. The test now waits for the replacement `Active` callback before shutdown and passes 3/3 targeted runs. The final three-run set had two full passes and one failure in `a_call_left_to_a_silent_connection_ends_once`. That test polls the production slot and passed alone in 13.376 seconds.

The net reduction is 236 lines across 25 files. Much of the diff is the mechanical transcript type migration.

## Item 4. Room deletion mutations

| Deleted test | Regression restored in production | Surviving failing test |
| --- | --- | --- |
| `room_two_peers_join_emits_remote_room_join` | Duplicate initial `RoomJoin` | `two_client_room_join_connects_and_reports_join` failed in 2.800 s with two joins instead of one. |
| `room_two_peers_join_remains_stable_without_leave` | Spurious `RoomLeave` while stable | The same survivor failed in 2.761 s with one leave instead of zero. |
| `room_reconnect_does_not_emit_stale_room_leave` | Duplicate leave for each real disconnect | `room_multiple_quick_reconnects_do_not_emit_stale_room_leave` failed in 3.176 s with four leaves instead of two. |

Two earlier stale-connection mutations did not exercise the reconnect scenarios and passed. They are retained in the evidence directory because they show these tests do not enter the duplicate-connection replacement branch. The final duplicate-leave mutation establishes assertion-level redundancy for the deleted reconnect test, but it does not establish coverage of that replacement branch.

Both surviving tests passed after the deletions. The full timing set had one assertion failure and one run with three timeouts under load averages of 42–57, followed by a full 254-test pass.

## Item 5. Deadline work

The readiness test now uses a current-thread paused Tokio clock. A default `NetworkConfig` avoids the shared relay, whose `tokio::spawn` plus blocking `RELAY_DETAILS.wait()` deadlocks a current-thread runtime. The test passes in 14 ms and passed 3/3 runs in 34 ms total. The previous test waited for the production 30-second deadline.

The per-handle timing prototype reached a compiling production-default state, and several test conversions were started. Those edits were reverted before the commit. The incomplete diff is saved only as item5-incomplete-timing.patch. No time saving or merge recommendation is claimed for that design. Other offer, acceptance, prompt-pause, stalled-peer, and room deadline tests remain unconverted.

Source review corrected the audit's `ACCEPTANCE_WINDOW` claim. That constant exists in call-slot unit tests. Production acceptance continuity uses `PARKED_ACCEPT_TRANSFER_TIMEOUT`, which aliases `HELLO_TIMEOUT`.

## Audit corrections and merge assessment

- Byte fixtures add 311 net lines before any codec sharing. They are a prerequisite cost, and the field-order mutation justifies it.
- The builder and callback-spec slice saves 52 net lines. The larger audit estimates should be retired.
- The gate and event-log slice saves 236 net lines and adds one test. It also touches 25 files, so review cost is substantial.
- The three room deletions remove 281 lines and retain mutation catchers. The reconnect scenarios do not exercise duplicate-connection replacement.
- Paused time works for the pre-network readiness test only after removing its relay dependency. It is not evidence that the real-transport deadline tests can use paused time.
- The `Timing` experiment was incomplete. The audit's small production-change estimate and claimed deadline savings are still unverified.

Items 1, 2, and 4 are useful merge candidates. Item 3 needs failure triage and reviewable mechanical pieces before a merge decision. Item 5 should contribute only the readiness conversion from these patches.

## Final verification

`cargo fmt --manifest-path rust/Cargo.toml --all` completed with no diff. `cargo clippy --manifest-path rust/Cargo.toml -p telepathy_core` reported `No issues found`.

Main suite, retries disabled and three stress iterations:

```text
Summary [  21.872s] 3/3 stress run iterations: 3 passed
```

Core integration suite, retries disabled and three stress iterations:

```text
Summary [ 162.497s] 3/3 stress run iterations: 2 passed, 1 failed
```

The third iteration ran 152 of 254 tests before stopping. It had 147 passes, two failures, and three timeouts. The failures were `a_session_lost_long_after_the_acceptance_ends_the_call_at_once` and `frontend_events_hang_up_during_device_setup_never_emits_connected`. The timeouts were `normal_call_input_realtime_denied_keeps_call_connected`, `room_input_stream_error_surfaces_local_message`, and `accepting_callee_stale_input_device_notifies_both_sides_and_releases_slot`. No retry was run.

Logs are final-main-stress3.log and final-core-stress3.log.
