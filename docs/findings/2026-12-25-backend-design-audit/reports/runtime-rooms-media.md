# Room and media findings: runtime reproduction

Source: `614213e1`, in the throwaway worktree `/home/coder/workspaces/telepathy-worktrees/backend-audit-room`. Nothing was committed or pushed.

Every patch adds test code only and removes no line. Each applies alone to `614213e1`, and `all.patch` holds everything. Each log starts with its command. Tests ran on Linux with mock audio hosts, three times each with retries off. Every pass or fail below was the same in all three runs. Timings vary and are given as ranges. nextest prints a failing test twice in a log, once live and once in its summary.

"Injected only" means the wrong result was seen, but only with a pause or fault that the test supplies.

## Results

| Finding | Result | Test | Observed output | What a user would see |
| --- | --- | --- | --- | --- |
| ROOMX-01 | **Refuted** | `roomx_01_member_rejoins_on_the_same_session_after_its_output_ended`, `roomx_01_member_rejoins_on_a_new_session_after_its_output_ended` (both pass) | `[Join, Leave, Join, Leave]` and `[Join, Join, Leave]` | Nothing wrong. The member disappears from the list on leaving. |
| MEDIAX-01 | **Injected only** | `mediax_01_a_finished_rooms_collector_keeps_the_next_calls_overlay` | Overlay goes from `(42, true)` to `(0, false)`. Five seconds later it is `(42, false)`. | Windows overlay shows "Disconnected" for the rest of the call. Latency recovers at the next sample. |
| MEDIA-01, local stop | **Injected only** | `media_01_local_stop_does_not_hold_up_chat`, `media_01_local_stop_does_not_hold_up_hang_up` | Both reach the peer after 2.00 s, when the held worker is released | Chat and hang-up stall until the video process has exited |
| MEDIA-01, peer stop | **Injected only** | `media_01_peer_stop_does_not_hold_up_chat`, `media_01_peer_stop_does_not_hold_up_hang_up` | Same, 2.00 s | Same, although the other person stopped the share |
| ROOMX-03 | **Injected only** | `roomx_03_a_replaced_session_is_not_admitted_after_its_output_opens` | One `RoomJoin` from the replaced session | Nothing visible. Membership settles once the new session joins. |
| MEDIA-03, direct call | **Reproduced** | `media_03_direct_call_headset_selected_while_ringing`, `media_03_direct_call_noise_suppression_turned_off_while_ringing` | A 440 Hz tone is heard at 1310 Hz | The other person hears the caller about three times too high for the whole call |
| MEDIA-03, room | **Injected only** | `media_03_room_headset_selected_during_the_join`, `media_03_room_noise_suppression_turned_on_during_the_join` | 1310 Hz and 147 Hz | Members hear the speaker at the wrong pitch until the speaker rejoins |
| ROOMX-06 | **Reproduced, narrower than claimed** | `roomx_06_a_members_output_failure_keeps_the_healthy_leg` (fails), `roomx_06_the_other_members_stay_in_the_room` (passes) | Local user gets `CallEnded("Audio device error")`. The others get one `RoomLeave` for that user. | The user whose speaker failed to open is dropped from the room. Everyone else stays. |
| ROOMX-02 | **Reproduced, effect overstated** | `roomx_02_a_failed_device_open_is_returned` | Join returns `Ok(())`, then `CallEnded("Audio device error", false)` | An error dialog in both cases, with different text |
| ROOMX-04 | **Reproduced** | `roomx_04_finished_room_controllers_are_not_retained` | 25 handles retained after 25 rooms, all finished | Nothing. The controller future is 2,688 bytes. |
| ROOMX-05 | **Injected only** | `roomx_05_a_timed_out_room_task_is_stopped` | With `flutter`, the task still holds its resource 60 s after the join gave up. Native-only build passes. | Nothing today |
| MEDIAX-02 | **Injected only** | `mediax_02_a_refresh_does_not_hold_up_cached_reads` | The cached read does not return within 14 s while a refresh is held | Starting or answering a share waits for a settings refresh |
| MEDIAX-03, full output device | **Refuted** | `mediax_03_a_full_speaker_does_not_grow_the_output_queue` (passes) | 0 of 6,000 frames queued | Nothing |
| MEDIAX-03, stalled worker | **Injected only** | `mediax_03_a_blocked_output_processor_does_not_grow_the_queue`, `mediax_03_an_undrained_input_queue_is_bounded` | 5,999 and about 6,200 frames queued | Not shown to be reachable |

## Notes per finding

### ROOMX-01

The claim says the old id stays in `peer_connections` and suppresses the new connection's leave. A rejoin overwrites that entry (`room/controller.rs`, `peer_connections.insert(state.peer, connection_id)`), so the new leave matches. The only leave that is ignored is the old connection's, which is correct because the member is present on the new one. The second test waits for `room_leave_stale_connection` in the log, so it does cover that order.

The tests end the output with a mock device whose write fails. The real `RingBufferOutput::write_samples` never returns an error.

### MEDIAX-01

The forced test does not poll the old collector until the next call has started. The control joins it first and passes.

I also measured without a pause (`mediax_01_measure_unforced_overlay_clears`), setting `CONNECTED` the instant `end_call` returned. Between 2 and 34 of 500 handovers per batch were cleared, the latest 7.2 ms after `end_call` returned. A real next call needs a network exchange and device setup before it sets `CONNECTED`, so I did not see this with two real calls. The release order in the claim is right.

Command: `cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --lib --features native --no-fail-fast --retries 0 -j 1 --stress-count 3 --success-output immediate -E 'test(/measure_unforced|roomx_04_measure/)'`

### MEDIA-01

A gated worker stands in for FFmpeg. The control shows chat and hang-up reaching the peer within a few milliseconds while a share runs and nobody stops it.

The size of the real stall is the time a killed child takes to exit. For a stand-in `ffplay` that ignores SIGTERM, the slowest of 20 stops was between 0.6 and 1.3 ms per run. Real FFmpeg, Windows and hardware encoders were not tested. That measurement needs `fake-bin` first on `PATH`, as in the logged command.

### ROOMX-03

The mock host parks `open_output` until the replacement session is current. The controller handles joins in order, so the replacement's join always follows and takes over. The consequence test ends with `[Join, Join, Leave]`. The existing test `room_session_collision_handoff_keeps_membership_until_replacement_is_admitted` wants the old transport to stay effective until the replacement is admitted, so admitting the old session may be acceptable.

### MEDIA-03

The direct-call case needs no pause. The caller announces its rate when the call is placed and opens the microphone when it is answered, so the whole ringing time is the window. The tests use a 48 kHz default microphone and a 16 kHz headset. Two devices with the same rate would not show it.

In a room the window is only the join itself. The mock host parks the sample-rate query to hit it.

Controls: no change, and the headset selected beforehand, for a direct call and a room. All were heard at 430 to 437 Hz.

### ROOMX-06

Evidence of intent:

- `stale_output_device_ends_room_call_and_allows_retry` and `room_output_setup_synchronous_failure_clears_state_and_releases_slot` assert that the local room ends. Both have only two members, so neither covers a healthy third person.
- `room_input_stream_error_removes_only_failing_peer` asserts that the other members keep their room.
- `docs/solutions/runtime-errors/room-task-outcome-bounded-timeouts-2026-07-28.md` says to match a failure's verdict to what it can affect. It covers task timeouts, not device opens.

I found no document that decides the case of one failed open among healthy members. The device that failed is the local user's own, so ending the local room may be intended.

### ROOMX-02

The control shows a failed rate query returned as an error with no `CallEnded`. From reading `call_start_lifecycle.dart` and `main.dart`, both routes show a "Call failed" dialog. The Flutter side was not run.

### ROOMX-05

`abort_room_task` does nothing when the `flutter` feature is on, and that is the default feature. The test uses a task that ignores cancellation. The room's input, output and statistics workers all select on their cancellation token, so I found no current worker that would outlast the five-second join.

### MEDIAX-02

The probe is held by the test. I did not measure how long a real FFmpeg refresh takes.

### MEDIAX-03

Both queues are unbounded, as claimed. A device that stops draining does not fill the output queue, because the processor drops frames when `is_full()` is true.

I also tried a speaker that takes 1.5 s to open while the microphone is already capturing. The delay was about 1 s after the first second and 40 to 180 ms by the fifth, against 20 to 50 ms in the control. The receiver's 32-frame jitter limit discards most of the backlog.

## Not covered

- Windows, macOS, iOS, Android and the web build.
- The Flutter interface. User-visible effects are read from the Dart and overlay source.
- Real audio devices and real FFmpeg.
- MEDIA-03 with the callee changing settings.

Early runs and helper scripts are in `exploratory/`. They are not needed to repeat the results.
