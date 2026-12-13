# Telepathy Core actor refactor, stage 0

Use this baseline when changing ownership in the [actor plan](2026-12-12-001-refactor-telepathy-core-actors-plan.md). Stage 0 changes tests only. The base is `3617532` with the plan added in `f77d0a0`.

## Repeatable checks

Use the [verification commands](2026-12-12-001-refactor-telepathy-core-actors-plan.md#verification-for-implementation) on Linux. For the stress run append `--profile ci-stress --stress-count 10` to the integration command. Check the JUnit report with `python3 .github/scripts/report_flakes.py nextest rust/target/nextest/ci-stress/junit.xml` before the next run overwrites it.

| Suite | Base | Stage 0 |
| --- | --- | --- |
| Main Rust | 362 passed, 2 ignored | 362 passed, 2 ignored |
| Core integration | 152 passed | 151 passed |
| Core integration stress | 1,520 passed, no retries | 1,510 passed, no retries |

Two slot-only cases moved into existing unit tests and one readiness test was added. Both ignored player tests predate this branch. The base used default concurrency. For stage 0 run the suites separately with `--retries 0` and `--test-threads 14` for stress or `--test-threads 12` for one pass. Overlapping suites exhausted host threads (OS error 11), invalidating a single pass and causing four retries during the first stress run. The table excludes those attempts.

The CLI built and passed the all-targets check. The system-test harness passed 39 checks with two kernel topology tests skipped. The relay and DNS containers were healthy, but the host denied the namespace runner's UID mapping before scenarios could start. Verify the full CLI scenarios in [CI](../../.github/workflows/system-tests.yml).

The following are medians in seconds of the ten JUnit `testcase` durations per test. Each includes fixture setup, assertions, intentional waits and shutdown. These numbers can flag changes to investigate. They cannot isolate operation latency. The audio test now stops on frame progress, so its durations measure different observation windows.

| Case | Base | Stage 0 |
| --- | ---: | ---: |
| `start_manager_and_waits_for_runtime_application` | 0.292 | 0.305 |
| `race_state_lifecycle_shutdown_does_not_wait_for_stalled_stopped_callback` | 0.275 | 0.257 |
| `race_state_lifecycle_restart_invokes_manager_states_in_order_past_stalled_stopped` | 0.526 | 0.527 |
| `six_peer_room_builds_the_canonical_mesh` | 3.064 | 2.893 |
| `room_peer_leave_and_rejoin_reestablishes_mesh` | 15.974 | 16.021 |
| `audio_frames_play_in_order` | 5.784 | 1.988 |
| `reset_sessions_cancels_parked_accept_prompt` | 0.776 | 0.822 |

One separate stage 0 trace of the six-peer mesh recorded a median endpoint setup of 246 ms across six managers. After leaving the room, the median interval from `manager_teardown_start` to `endpoint_closed` was 1.02 ms. The first and last of 30 `room_join_received` events were 723 ms apart. These intervals cover specific phases and exclude callback completion. To repeat, set `RUST_LOG=telepathy_core=debug` and append `--no-capture -E 'test(=room_lifecycle::six_peer_room_builds_the_canonical_mesh)'` to the integration command. Read `elapsed_ms` on `manager_endpoint_setup` and pair teardown events by manager ID.

Keep these observable results alongside the timings.

- A restart with a stalled `Stopped` callback invokes `Starting → Active → Stopped → Starting → Active`. A superseded setup invokes `Starting → Stopped → Starting → Active`. The new repeated readiness test also checks the last `Stopped` after shutdown and the replacement endpoint at readiness.
- A normal hang-up is silent locally and delivers one remote `CallEnded("", true)`. A busy peer produces localized copy with the contact's nickname.
- Each of six room members retains five sessions and sees exactly one join and zero leaves per remote before teardown. Preserve the separate leave and rejoin test.

The four [original sources](https://github.com/chanderlud/telepathy/tree/3617532a6ac1ff4e339f767c81c3db18a37c5bdf/rust/telepathy-core/src) have the following production / test line counts at the base, including blank lines and comments. Count each top-level `#[cfg(test)]` module from the attribute through its closing brace. Only the test section of `internal/state.rs` changes in stage 0, growing by five lines.

| File | Production | Tests |
| --- | ---: | ---: |
| `internal.rs` | 1,174 | 93 |
| `internal/core.rs` | 5,670 | 783 |
| `internal/state.rs` | 1,361 | 1,055 |
| `internal/helpers.rs` | 967 | 0 |

## Tests migrated

The [integration tests](../../rust/telepathy-core/tests/core_integration_test) had 190 direct accesses through the handle's `inner` at the base and have 157 after stage 0. Count field chains across line breaks, excluding comments and unrelated audio wrappers. Count a cloned handle once and inspect its later uses separately. The same access can serve many tests.

| Previous dependency | Evidence retained or added |
| --- | --- |
| Seven identity writes and nine waits for `manager_active` | Seven builders use `start_ready_manager` with `set_identity` and `start_manager_and_wait`. After contact removal, wait for the selected revision. `repeated_readiness_waits_follow_identity_changes_without_duplicate_starts` checks idempotence. `runtime_readiness` keeps the separate nonblocking and gated starts. |
| Contact removal with an incoming accept parked | `race_session_collision_stop_session_lets_parked_incoming_session_survive` observes cleanup of the old session with D before releasing C's lookup. Applying the new revision early fails the test. Check that C left no ghost session. |
| Stable UUID polling for fresh pairs | `wait_for_initial_sessions` waits for both peers' first Connected callbacks at 25 sites in audio, device, call copy, session, transport and video tests. The subsequent call, media or command verifies usability. Preserve UUID checks where distinguishing successors matters. |
| Internal volume write, start permit and five-second sleep | `audio_frames_play_in_order` calls the public volume and call methods, waits for 30 output frames, then verifies their starting index and order. |
| Forced audio slot in two busy tests | `outgoing_call_busy_emits_localized_copy` and `raw_internal_error_strings_never_reach_call_ended` wait for audio output to open during a real audio test. Check “Björk is busy” and exclude raw errors. |
| Empty map after peer rejection | `classical_peer_is_rejected_in_both_roles_over_classical_relay` checks that lookup was never called and a public call returns the missing-session error. |
| Listener UUID polling and two map write barriers during glare | `caller_cancel_during_glare_allows_immediate_room_join_without_second_prompt`, `reset_sessions_cancels_parked_accept_prompt` and `parked_accept_prompt_expires_when_caller_hangs_up_before_adoption` park the winning connection at contact lookup. Observe the old peer's prompt stop and cleanup before acting. Check immediate room reuse, one cancellation on reset or one on confirmed expiry. The expiry test now actually awaits hang-up before checking cancellation. |
| `cancelled_start_call_releases_only_acquisition_time_ownership_not_post_acquisition_state` | [Slot unit test](../../rust/telepathy-core/src/internal/call/slot.rs) `call_slot_acquisition_snapshot_does_not_release_post_acquisition_transition` checks the pending peer and preserves the exact active owner after a stale release in the same generation. |
| `cancelled_start_call_releases_only_acquisition_time_ownership_not_replacement_generation` | `call_slot_acquisition_snapshot_does_not_release_replacement_generation` checks that reacquisition changes the generation and a stale release leaves the complete replacement snapshot intact. Both former integration cases exercised slot methods only. |

## Remaining dependencies

Use the [module layout from stage 1 onward](2026-12-12-001-refactor-telepathy-core-actors-plan.md#module-layout-from-stage-1-onward) for all migrations below. The size table records historical paths. Move each regression test with the transition it protects and retire the old access when equivalent coverage is in place. Room tests follow `room/` in stage 2, manager tests follow `runtime/` in stage 3, and peer map and replacement tests follow `directory/` in stage 4. Stage 5 separates session negotiation in `session/` from active calls in `call/`.

Keep the tests below running until a production transition can reproduce the same ordering. Land the replacement before removing its lock or channel. Retain real competing connections alongside owner-level tests for exact UUID and generation decisions.

Direct counts changed from 60 to 52 session reads, 20 to 18 writes and 56 to 50 slot accesses. At stage 0, 33 room generation reads, two map clones, one core clone and one start sender access remained. The following checklist includes uses through aliases and notifications on captured sessions.

| Stage | Test or group | Required ordering and assertion |
| --- | --- | --- |
| 1a | Slot assertions in `common`, call, room, transport and video tests | Preserve idle, pending peer, active generation and room owner checks on the slot. Keep immediate reuse and absence of phantom calls on the public path. |
| 1c–2b | `cold_room_join_admits_member_before_room_state_publication`, room generation and device failure checks | The cloned core observes no published room during gated device setup. Check early admission, exact generation on retry and no publication after failure or cancellation. |
| 2a–2b | `cancelled_room_join_while_queuing_members_resolves_and_tears_down` | Hold the cloned map during member lookup after publication. Cancel and verify that teardown completes and clears the generation. |
| 2b, 3b | `room_reconcile_discards_stale_generation_after_teardown` | Block reconciliation through the cloned map. An old snapshot cannot dial after teardown and rejoin. |
| 2b, 5a | `aborted_room_admission_discards_latched_start_call_permit`, `room_end_releases_slot_and_allows_rejoin` | Inject latched starts during admission and live room legs. Abort or leave without a phantom direct call or stale leave on rejoin. |
| 3b | `race_room_controller_shutdown_never_returns_while_join_controller_is_in_setup` | Stage 3 replaced `start_sender.closed()` with `wait_for_manager_exit()` before opening the input gate. The manager must have passed room drain. The earlier Stopped callback alone cannot prove this. |
| 3c–4c | [Readiness tests](../../rust/telepathy-core/tests/core_integration_test/runtime_readiness.rs) for starts stalled on a full queue | A held map writer parks the first dequeued dial. Fill all eight remaining entries, then prepare a switch while a tenth start waits. Preserve drop, commit and contact isolation checks when the directory replaces the map barrier. |
| 4a–4c | Session reads in `common`, manager dials, session collisions, calls and rooms | Preserve exact replacement UUIDs, absence after drain, single winner, buffered delivery and mesh cardinality. A historical Connected callback cannot identify the current owner. |
| 4b–4c | `cancelled_idempotent_retry_preserves_original_pending_call_generation` | Cancel a retry between validation and reservation. The original generation and offer remain live. |
| 4b | `stale_collision_loser_cleanup_preserves_replacement_pending_outgoing` | Publish the winner before predecessor cleanup. Keep the pending outgoing intent on the winner. |
| 4b | `deferred_collision_before_prompt_preserves_original_call`, `aborted_deferred_collision_terminalizes_original_call_once` | Stop before prompting and deliver one replacement prompt. Separately abort the candidate before predecessor stop and verify one terminal event and slot release. |
| 4b | `caller_hang_up_racing_callee_glare_win_releases_callee_slot`, `transferred_accept_prompt_timeout_cancels_without_reparking` | Install the winner before releasing the old goodbye and allow immediate room reuse. Separately hold replacements through offer expiry and reject a second transfer. Drive the deadline with a controlled clock when extracting the policy. |
| 4b, 5a | `accepted_prompt_on_stale_session_aborts_before_hello_ack`, `stale_incoming_prompt_transport_stop_releases_slot_before_room_join` | Remove after acceptance so the stale session cannot connect, then retry. Separately remove with the prompt live, stop transport and join a room. |
| 4b | `stale_session_with_fresh_replacement_does_not_send_busy`, `stale_session_with_no_replacement_closes_connection_promptly` | Replace or remove during a pending Hello. Check no Busy against a fresh owner and prompt closure when absent. |
| 4b | `room_replacement_map_mismatch_tears_down_deferred_predecessor` | A third UUID prevents either displaced room session from being restored. |
| 4b, 5a | `race_call_negotiation_stale_session_start_call_reports_spurious_already_active` | Install a fresh session and signal the displaced one. Suppress stale terminal events and allow the winner to re-drive. |
| 4c | `shutdown_cancels_deferred_listener_candidate_before_stream_bootstrap` | Block the remote map before bootstrap. Shutdown must cancel the waiting candidate and release ownership. |

Remove `SessionState::new_for_test` only after the fresh replacement, third room UUID and stale negotiation cases have equivalent coverage. Keep the peer-specific prompt log markers until the directory can prove parking and expiry directly.

**Status after stage 6.** Every test in the table still runs. None reaches internal state: the handle's `inner` field is gone and the session map lives inside the directory task. The tests force their orderings with gated contact lookups, parked status and prompt probes, scripted peers and the handle's observers. Stage 4 removed `SessionState::new_for_test` once directory state tests reproduced the exact UUID and generation orderings. The prompt log markers stay because expiry still runs in incoming negotiation. See the [stage 6 checkpoint](2026-12-12-001-refactor-telepathy-core-actors-plan.md#6-remove-the-obsolete-core-and-verify-the-result).
