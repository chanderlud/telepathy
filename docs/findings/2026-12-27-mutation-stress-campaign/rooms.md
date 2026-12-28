---
title: Mutation and stress campaign, rooms, directory and runtime
date: 2026-12-27
module: telepathy-core
tags: [mutation-testing, stress, rooms, room-dial-scheduler, session-directory, session-manager, frontend-events]
problem_type: test-coverage
---

# Mutation and stress campaign: rooms, directory and runtime

Base: `origin/master` a485f97b. Branch: `codex/msc-rooms`. Scope: `internal/room/`,
`internal/directory/`, `internal/runtime/`, `internal.rs`, `internal/frontend_events.rs` and
`internal/callbacks.rs` in `rust/telepathy-core/src/`, with their unit tests and the `room/`,
`runtime/` and `frontend/` integration tests.

## Findings

| ID | Kind | Severity | Status | One line |
|---|---|---|---|---|
| MS-ROOMS-01 | Bug | High | Fixed | `shutdown()` waits forever for a room that was published between two manager lifetimes. Confirms room-2-2 |
| MS-ROOMS-02 | Bug | High | Fixed | A room member that comes online more than about a minute after the other is never dialed |
| MS-ROOMS-03 | Bug | Medium | Fixed | Absent members can keep a reachable member of a large room waiting for its first dial for half an hour or longer |
| MS-ROOMS-04 | Bug | Medium | Fixed | A contact that was being dialed for a room shows as connecting forever once the user leaves |
| MS-ROOMS-05 | Bug | Low | Fixed | A session that leaves a room drops the request to offer the next one. This is room_controller-4 |
| MS-ROOMS-06 | Bug | Low | Fixed | The backoff for offering a room again never starts over |
| MS-ROOMS-07 | Bug | Low | Fixed | A member ID that cannot be read is left out, and the user waits in another room |
| MS-ROOMS-08 | Bug | Low | Fixed | A member listed twice cancels itself out of the room hash |
| MS-ROOMS-09 | Missing test | Medium | Added | No test let a session worker panic |
| MS-ROOMS-10 | Weak tests | Low | Improved | Mutants of the directory, the registry, the scheduler and the chat limits passed every test |
| MS-ROOMS-11 | Weak test | Low | Fixed | The frame limit test built its own codec |
| MS-ROOMS-12 | Flaky test | Low | Fixed | A room leg test waited for one of two events that race |
| MS-ROOMS-13 | Flaky test | Low | Fixed | A relay test gives the relay ten seconds, which a starved machine can exceed |
| MS-ROOMS-14 | Growth | Medium | Fixed | A room member that joins and leaves again and again fills the memory while the frontend answers nothing |
| MS-ROOMS-15 | Bug | Low | Fixed | A contact that is started right after its session ended is never dialed |
| MS-ROOMS-16 | Bug | Low | Fixed | A room keeps a member whose session stops at the moment of its admission |
| MS-ROOMS-17 | Bug | Medium | Fixed | A room that ends because its manager lifetime does is not reported |
| MS-ROOMS-18 | Bug | Low | Fixed | A room member that is saved as a contact shows as online after it has gone |
| MS-ROOMS-19 | Flaky test | Low | Fixed on `codex/msc-calls` | A session test takes a log line for the end of a session |
| MS-ROOMS-20 | Growth | Medium | Fixed | A contact that reconnects again and again fills the memory while the frontend answers nothing |
| MS-ROOMS-21 | Growth | Medium | Fixed | So does a contact that calls again and again, with up to 4 MiB for each call |
| MS-ROOMS-22 | Growth | Low | Fixed | Each session of a call had its own limit of video events that wait for the frontend |
| MS-ROOMS-23 | Flaky test | Low | Fixed, cause suspected | The video transport tests connect over every network of the machine |

### MS-ROOMS-01: a room published between two manager lifetimes holds shutdown forever

**Location.** `TelepathyHandle::shutdown` in `internal.rs`, `Iteration::drain` in
`runtime/manager/iteration.rs`, `RoomJoins::join` in `room/join.rs`.

**Mechanism.** Shutdown cancels a join that is not published, waits for the manager and joins the room
controllers. Only `Iteration::drain` ends a published room, through `reset_active`. A join does not
belong to a manager lifetime and can publish after the drain of the one it started in. If the next
lifetime is still setting up its endpoint at shutdown, it returns without a drain, and
`join_controllers` waits for a controller that nobody told to end.

**Trigger.** A join whose microphone is slow to open, a change of identity or a failed worker that ends
the lifetime, and a shutdown while the relay is not reached yet.

**Reproduction.** `a_room_published_between_two_manager_lifetimes_ends_at_shutdown`. Without the fix
shutdown had not returned after 8 seconds. With it the test takes 0.4 seconds.

**Fix.** 99956e91. [Write-up](../../solutions/runtime-errors/room-published-between-managers-holds-shutdown-2026-12-27.md).

### MS-ROOMS-02: a member that comes online late is never dialed

**Location.** `RoomDialScheduler::take_ready` in `runtime/room_dials.rs`.

**Mechanism.** `dial_targets` lets only the member with the lower key dial. The scheduler stopped after
ten failed dials. A member that is no contact of the other has no session, does not dial and is not
dialed any more.

**Trigger.** The member with the lower key joins first. The other one starts its app after the tenth
dial, 51 seconds later when each dial fails at once.

**Reproduction.** `room_retries_when_the_canonical_peer_starts_late` with its wait raised from 300 ms to
100 seconds. Before the fix the tenth and last dial came after about 60 seconds, and neither side had a
session 60 seconds after the second member started. With the fix it passes in 120 seconds. That run is
too long for the suite, so `an_absent_member_is_dialed_at_the_longest_backoff_until_it_comes` guards it.

**Fix.** a36d63ad. [Write-up](../../solutions/runtime-errors/room-member-that-joins-late-is-never-dialed-2026-12-27.md).

**Why there is no limit.** The limit came with the scheduler in July (7f779641) to "bound the work for
an unreachable peer". No measurement or incident is recorded for it. runtime-3 of the network race
audit kept it and named the recovery it needs, which is that the peer dials or the user starts the
session by hand. A room has neither.

**What it costs.** A dial to a silent address was measured with a UDP socket that never answers. It
sent 8 packets (9.6 KB) in 10 seconds and 14 packets (16.8 KB) in 30. iroh sends on every path it knows,
so a member with a relay and two addresses costs about three times that.

| Absent members | Dials per minute | Sent per minute and path | Longest wait of a member that comes online |
|---|---|---|---|
| 1 | 1.5 | 14 KB | 40 s |
| 5 | 7.5 | 72 KB | 40 s |
| 64 | 96 | 920 KB | 40 s |
| 255, address known | 96 | 920 KB (123 kbit/s) | 160 s |

These rates follow from the limits. A review ran the real scheduler for the largest room with 16
members online and 239 away. Every member had its first dial after 140 seconds and nobody was dialed
twice before that. Over ten minutes it made 976 dials, about 1.6 a second.

A member that publishes no address is given up as soon as the lookup ends and looked up again after 30
seconds. In a room with 255 of those that is about 500 lookups a minute. Before the fix the same rates
applied to the first minute or so of a room.

The effect on a phone's battery was not measured. A room keeps the microphone open and a connection to
the relay, so the radio is in use with or without these dials.

**What the app shows.** Each dial still reports `Connecting` and then `Inactive`. During a room the
room's panel takes the place of the contacts list in both layouts (`home_page.dart`), so nothing
flickers. After the room the last status is `Inactive` (MS-ROOMS-04).

### MS-ROOMS-03: absent members keep a reachable one waiting

**Location.** `RoomDialScheduler::take_ready`, `open_room_session` in `session/connect.rs`.

**Mechanism.** Four dials ran at once. A dial to a member that does not answer runs for 30.0 seconds
(measured), and the scheduler took the ready members in hash order. The first ones in that order were
ready again after their short first backoffs and took the places again.

**Trigger.** A room in which more members are away than there are places.

**Reproduction.** `every_member_is_dialed_before_an_unreachable_one_is_dialed_again` failed with 28 of
32 members still waiting for their first dial. With fair order alone,
`a_member_of_the_largest_room_is_dialed_within_three_minutes` still had 231 of 255 waiting.

**Fix.** 769c3b40 dials the member that has waited longest. 32018751 ends a room dial after 10 seconds
and runs 16 at once. One round of 255 absent members takes 160 seconds, where four places of 30 seconds
needed 32 minutes. A member that needs more than 10 seconds to answer is no longer reached.

### MS-ROOMS-04: a contact stays "connecting" after the user leaves a room

**Location.** `open_room_session` in `session/connect.rs`.

**Mechanism.** The dial reports `Connecting`. A dial that leaving the room cancelled reported nothing
more. `contact_widget.dart` shows its retry button only for an inactive contact.

**Trigger.** Join a room with a contact that is offline, and leave while it is being dialed.

**Reproduction.** `leaving_a_room_ends_the_connecting_status_of_a_member_still_being_dialed` waited 10
seconds in vain for `Inactive`.

`a_member_that_answers_after_the_user_left_ends_its_connecting_status` covers the other way in which a
dial outlives its room. The member finishes its handshake while the room still closes the microphone.

**Fix.** 130c8927. [Write-up](../../solutions/runtime-errors/contact-stays-connecting-after-leaving-a-room-2026-12-27.md).

### MS-ROOMS-05 and MS-ROOMS-06: a rejoin can wait for the other member's longest backoff

**Location.** The end of `room_handshake` in `session/room_handshake.rs`, `RoomDialScheduler::rearm`.

**Mechanism.** Joining a room latches a request, with the room's generation, on the session of each
member. A session that left its previous room took any latched request and its generation. The member
with the lower key then has to offer the room, with a backoff per room that only grew. A member that
had been away for a few minutes left it at 30 seconds, also after it had been admitted again.

**Trigger.** Leave a room and join it again before the session has finished leaving. The window is
short and needs two threads.

**Reproduction.** Unit tests of both steps:
`a_room_that_ends_discards_only_a_request_to_offer_itself` and
`an_admission_starts_the_rearm_backoff_over`. The interleaving was not forced end to end.

**Fix.** 91228b09 and cdb00de4. [Write-up](../../solutions/runtime-errors/room-leg-drops-the-next-rooms-trigger-2026-12-27.md).

### MS-ROOMS-07 and MS-ROOMS-08: the core joined another room than it was given

**Location.** `RoomJoins::join`, `room_hash` in `room/registry.rs` and its copy in `flutter/utils.rs`.

**Trigger.** `telepathy-cli` passes `join_room` members on unchecked. The app checks the IDs and
removes repeats, and always did, so in the app only a profile file that something else wrote can
contain a repeat.

**Reproduction.** `a_room_with_a_member_id_that_cannot_be_read_is_refused` got `Ok(Some(1))` for an
empty ID. `a_member_listed_twice_does_not_change_the_room` got two different hashes.

**Fix.** 618fcddd, 2c7e60b5 and ccd2e81d, which leaves one definition of the hash. Its value for lists
without repeats is pinned. [Write-up](../../solutions/runtime-errors/room-with-an-altered-member-list-2026-12-27.md).

### MS-ROOMS-09: a session worker that panics

`a_session_that_panics_restarts_the_manager_and_every_session` lets the audio driver panic during the
setup of an incoming call. The manager reports `Stopped`, `Failed`, `Starting` and `Active`, and a
session with an uninvolved contact is replaced. The behaviour was right.

### MS-ROOMS-10 and MS-ROOMS-11: tests that let mutants pass

Added or changed, with what each now notices:

- `only_the_latest_dial_speaks_for_a_peer_without_a_session`: every condition on dial and session status.
- `a_start_that_waits_hears_of_a_removal_and_of_the_drain`: the wake-ups of `stop_peer` and `drain`.
- `the_users_own_call_is_settled_by_any_session_but_a_replaced_one`: both conditions of `settle`.
- `a_newer_candidate_owes_an_end_only_if_the_same_session_left_a_call_to_the_older`: what a newer
  waiting connection inherits.
- `a_removed_contact_takes_its_waiting_connection_with_it`, `a_joined_room_is_offered_on_the_sessions_of_its_members_only`.
- `a_withdrawal_leaves_those_of_other_offers_and_peers_alone`, `an_offer_is_remembered_while_its_caller_can_still_send_it_again`, `a_peer_is_being_dialed_until_its_last_dial_lands`: the records in `continuity.rs`.
- `an_unanswered_chat_may_reach_its_limits_and_overflows_past_them`: both limits, to the byte and the
  message.
- `a_member_dials_the_members_with_higher_keys_while_the_room_is_live`, `a_leg_that_is_not_the_pending_rooms_does_not_wait_for_its_plan`, `a_join_that_was_cancelled_or_lost_the_slot_is_never_published`: the room registry.
- `reconciling_again_neither_postpones_a_redial_nor_repeats_a_rearm`: the scheduler between two ticks.
- `session_codec_takes_the_largest_frame_and_refuses_a_longer_one_at_its_length`: the session's own
  codec instead of one built in the test.
- `a_microphone_that_fails_while_a_speaker_opens_still_ends_the_room`: room-2-1.
- `a_forwarded_event_waits_for_the_frontend_to_answer_the_one_before`: the test it replaces held the
  sender and not the frontend's answer, and never looked at the events.
- `a_handle_answers_from_its_own_directory`, `a_status_is_told_exactly_when_the_directory_decides_so`, `only_the_live_directory_answers_for_rooms_and_public_operations`: the methods that forward to the directory's state.
- `what_the_user_sets_reaches_the_audio_controls`: eleven public controls that no test reached.
- `a_cancelled_join_returns_once_its_room_has_released_the_slot`, `only_a_task_that_panicked_ends_the_room`, `a_task_that_does_not_stop_is_given_up_and_aborted`.
- `a_manager_that_cannot_start_waits_longer_after_each_failure`: without the waits a manager that cannot
  start reports `Failed` without a pause.
- `a_member_that_refuses_the_room_is_offered_it_again_with_a_growing_pause`: both conditions on admitted
  sessions in `reconcile_room_dials`.
- `an_unanswered_prompt_pauses_the_peer_until_the_user_accepts_or_calls_it`, and a check that a retired
  iteration stops counting as ready.

### MS-ROOMS-12: a test that needs the slower of two events

`the_later_leg_of_a_rejoined_member_is_retired_when_its_output_ends` closed a member's connection and
waited for the log line of the output task's end. The session's leave can reach the controller first,
which retires the leg as well and writes another line. The test failed twice in two isolated runs and
once in a run of the base code, and passed in the baseline. It now checks the outcome and passed 20 of
20 runs.

### MS-ROOMS-13: a relay test with a fixed limit

`relay_without_the_url_bound_handshake_is_refused_with_its_reason` waits ten seconds for the relay's
refusal. It failed once at a load of about 100 on 20 cores with a build beside it, and passed 12 of 12
runs in about 0.5 seconds each at a load of 45 to 60. The
limit was not what the test is about, so it is gone. The test now waits for each status the endpoint
reports, until the relay is shown as incompatible.

### MS-ROOMS-14: room events for a frontend that answers nothing

**Location.** `emit_until` and `dispatch` in `frontend_events.rs`, `RoomController::observe`.

**Mechanism.** A `Connected`, `RoomJoin` or `RoomLeave` that the frontend had not answered was kept until
the room ended. Nothing limited their number.

**Who can cause it.** One member of the room, with a client that joins and leaves again and again. The
user's own actions cannot, because leaving the room frees everything. A scripted member on loopback
reached these rates against a debug build:

| Member | Joins and leaves | Events per second |
|---|---|---|
| A saved contact, on one session | 850 per second | 2,560 |
| No contact, with a new connection for each | 65 per second | 196 |

Each round takes at least one round trip, so a member that is 50 ms away reaches about 20 per second. The
frontend also has to be stopped. One that runs answers a join or a leave at once.

**Reproduction.** A review emitted 100,000 joins and leaves to a frontend that answers nothing. The
memory grew by 115 MB, 1,148 bytes for each event. At 2,560 events a second that is 2.9 MB a second.

**Fix.** 5de8ee47. While one state of a member is unanswered, only the latest one waits, and the same
holds for the room's `Connected`. The largest room keeps at most 513 states. The tests check the bound,
the last state of each member after waking up and that nothing follows the end of the room.
[Write-up](../../solutions/runtime-errors/room-events-pile-up-for-a-stopped-frontend-2026-12-28.md).

### MS-ROOMS-15: a start right after a session ended is dropped

**Location.** `Iteration::dial` in `runtime/manager/iteration.rs`, `begin_direct_attempt` in
`directory/availability.rs`.

**Mechanism.** The worker of a direct dial also runs its session. The dial's attempt ended when the
manager handled the worker's exit, which is after the frontend has heard `Inactive`. A start in between
got the ID of the old attempt. The manager dropped it as stale, or as part of a dial that was over.

**Trigger.** A script or another program that reconnects as soon as it hears `Inactive`. The gap is well
below a millisecond, so a user who presses the retry button hardly meets it.

**Reproduction.** `a_start_right_after_a_session_ended_dials_again` failed 5 of 5 times, at the first or
second retry. The debug log shows `dial_ignored_stale_attempt`.

**Fix.** ee3e9be8. [Write-up](../../solutions/runtime-errors/start-after-a-session-ended-is-dropped-2026-12-28.md).

### MS-ROOMS-16: a room keeps a member whose session stopped at its admission

**Location.** `room_handshake` in `session/room_handshake.rs`.

**Mechanism.** The handshake looks for a stopped session before it looks at the admission. With both
ready it returned without a `Leave`, and the controller kept the member and its audio task.

**Trigger.** Deleting a contact in the moment in which it joins the room. The connection ends once the
other side closes it, and the member stays in the list until it joins again.

**Reproduction.** `a_member_whose_session_stops_at_its_admission_leaves_the_room`, a unit test that plays
the controller. The race was not met with two real clients.

**Fix.** 6e427024. [Write-up](../../solutions/runtime-errors/room-keeps-a-member-whose-session-stopped-2026-12-28.md).

### MS-ROOMS-17: a room that ends with its manager lifetime is not reported

**Location.** `RoomRegistry::reset_active` in `room/registry.rs`.

**Mechanism.** The drain of a manager lifetime gave the room's controller the signals of a hang-up, after
which it reports nothing. The frontend shows the room until it hears `CallEnded`, while the microphone is
closed.

**Trigger.** A worker that panics during a room, or `set_identity` during a room. The app calls
`set_identity` only at its start and is refused a restart during a room, so there it takes an internal
fault. `telepathy-cli` can do it at any time.

**Reproduction.** `a_room_that_ends_with_its_manager_lifetime_is_reported` counted no `CallEnded`.

**Fix.** 3222f4f4 and 62a32155. [Write-up](../../solutions/runtime-errors/room-that-ends-with-its-manager-is-not-reported-2026-12-28.md).
A shutdown during a room now reports the end of the room as well.

**The first fix was incomplete.** `reset_active` runs in the drain of each manager lifetime and once more in
the shutdown. A second call found the room cancelled by the first, took that for a hang-up and cleared
the mark, so a room whose controller was still closing the microphone ended unreported. A review found
it. The mark now stays. `a_room_reports_its_end_once_unless_the_user_hung_up_first` goes through the
orders of the calls and of a hang-up, and `a_room_that_closes_slowly_reports_its_end_once_at_shutdown`
holds the microphone across two lifetimes and the shutdown.

### MS-ROOMS-18: a room member saved as a contact stays online

**Location.** `session_outer` and `session_inner` in `session/idle.rs`, the end of `initialize_session` in
`session/bootstrap.rs`.

**Mechanism.** A session with a member that is no contact starts with a placeholder contact. Whether it
ends with the room, and whether its end is reported, was read from that placeholder for good.

**Trigger.** Saving a member as a contact while its session runs. The app covers its contacts list during
a room, so it takes the CLI or another frontend.

**Reproduction.** `a_member_saved_during_the_room_keeps_its_session_and_shows_its_end`. An earlier form of
it waited 20 seconds in vain for `Inactive`.

**Fix.** 2359d8ca. [Write-up](../../solutions/runtime-errors/room-member-saved-as-a-contact-stays-online-2026-12-28.md).

### MS-ROOMS-19: a test that takes a log line for the end of a session

`a_start_is_refused_while_the_contacts_only_session_finishes` in `session/stalled_peer.rs` waits for
`invalid_audio_header_rejected` and then expects a call to be refused. The session writes that line just
before it marks itself as finished, and a call that starts in between is accepted and ended with a notice.
The test failed once in a run of the whole suite and passed 20 of 20 alone. A pause of 5 ms before
`mark_finished` made it fail 3 of 3 times, without the change of MS-ROOMS-18. No public event marks the end
that the test needs, and accepting both outcomes would weaken it.

**Fix.** d1e17dbd on `codex/msc-calls`. The session logs `session_flushing` once it has marked itself as
finished, and the test waits for that line.

### MS-ROOMS-20 and MS-ROOMS-21: statuses and prompts for a frontend that sleeps

**Location.** `dispatch` in `frontend_events.rs`.

**Mechanism.** `flutter_rust_bridge` 2.13 posts an event to Dart when the core calls the handler, and
keeps an entry for the call until Dart answers. Neither goes away when the core drops the handler's
future. So an isolate that does not run keeps every event it was given.

- **MS-ROOMS-20, session statuses.** The core dropped its future for an older status of the same peer. That
  left one future for each peer, but bounded nothing on the bridge's side.
- **MS-ROOMS-21, prompts.** Nothing dropped or held back a prompt. The pause after a call that was given up
  limits how often one opens, and not how many pile up. A prompt carries the caller's ringtone of up to
  4 MiB, because the app plays custom ringtones by default.

**Who can cause it.** One contact, while the frontend answers nothing.

| Event | Rate over loopback, debug build | Kept for each | In an hour |
|---|---|---|---|
| Session status, one connection after the other | 46 to 59 per second | 720 to 860 bytes | 120 to 180 MB |
| Session status, four connections at once | 89 per second | The same | 230 to 275 MB |
| Prompt | Three at once, 7 in 32 seconds, about 4 per minute in the long run | Up to 4 MiB | Up to 1 GB |

The size of a status is what the bridge's own encoding and its entry for the call take in Rust. The copy
in Dart's heap was not measured. A connection needs a few round trips, so the rate of statuses falls with
the distance. The long-run rate of prompts follows from the limits in `prompt_limit.rs`: five calls and
then a quiet minute. The size of a prompt follows from the ringtone's limit.

**Fix.** ae3f09cf. The next status of a peer waits until the frontend has answered the one before, and a
newer one replaces it. After three unanswered prompts the next one waits, and is dropped with its call's
end, so the frontend hears nothing of it.

- A status is handed over before a call state or a prompt that was emitted after it.
- The manager's `Stopped` drops the statuses that wait, because the frontend forgets all of them then.
- A status that a dial waits for goes out at once and holds nothing back. The dial repeats nothing before
  its answer. The first version held later statuses back behind it, and
  `race_call_negotiation_stale_session_start_call_reports_spurious_already_active` failed every time.

A frontend that is awake answers within a round trip to Dart. It misses a status only if two newer ones
are emitted within that time.

**Tests.** Five in `frontend_events.rs`, and `a_frontend_that_slept_through_calls_gets_the_one_that_still_rings`
with a real contact that gives up four calls. Without the fix the frontend got all five prompts. 22 changes
to the new code were built by hand, and all are caught.
[Write-up](../../solutions/runtime-errors/room-events-pile-up-for-a-stopped-frontend-2026-12-28.md).

### MS-ROOMS-22: each session of a call had its own limit of waiting video events

**Location.** `VideoSessions` in `video/mod.rs`, `session_video` in `video/call/mod.rs`.

**Mechanism.** 67ebe77f refuses the shares of a peer once 64 video events wait for the frontend
(MS-VIDEO-02). The count was kept in the `VideoSessions` of one session. A session that replaces another
got a new count, while the events of the old one still waited.

**Trigger.** The caller of an accepted call connects again and sends its offer again, which moves the call
to the new session. It fills the limit there and repeats that, while the frontend answers nothing. It works
for ten seconds after the user accepted, because the acceptance moves with the call only for that long.

**Reproduction.** A review found it with sessions that a test built directly.
`the_sessions_a_call_moves_through_share_one_limit_of_waiting_events` in `video/call/tests/shares.rs` does it
over the wire, with a caller that replaces its session during the call. Eight sessions left 512 events. With
one acceptance, 231 sessions left 14,784 events in ten seconds over loopback in a debug build. After that the
callee did not take the call on another session.

**Fix.** d7d9add9. `FrontendEvents` keeps the count, so all sessions of the handle share it, and an event
counts until the frontend has answered it. Only new offers of a peer are refused. The start and the end of
every share that was admitted reach the frontend, also when its session was replaced while it ran. Seven
changes to the fix were built by hand, and all are caught.
[Write-up](../../solutions/runtime-errors/shares-offered-faster-than-the-frontend-listens-2026-12-28.md).

**Limit left as it is.** One contact can use up the shared limit, and the shares of another contact are
then refused until the frontend has answered. A frontend that answers nothing cannot take a call or show a
share either, so the user loses nothing by it.

### MS-ROOMS-23: video transport tests that use the machine's networks

`late_stream_from_an_earlier_session_is_refused_without_failing_the_waiting_one` failed once in ten rounds
of 135 tests with "client connects: timed out", after 30 seconds and before any video code had run. It
passed 100 of 100 times alone and in 30 more rounds. `IrohPair` in `video/transport/tests.rs` took iroh's
public preset and every address of the machine. That was one network card and eight Docker bridges, which
come and go with other test runs, and no loopback address. That a bridge changed at that moment is a
guess. dcbba6c9 binds loopback alone, as the other tests do.

### What a peer can send to a frontend that sleeps

| Event | Caused by a peer | Bound |
|---|---|---|
| Session status | A contact connects and leaves, or a room member is dialed again | One with the frontend and one waiting for each peer, one more for a dial of the user, and one more for each call event or prompt that follows (MS-ROOMS-20) |
| `IncomingCall` | A contact calls | Three with the frontend and one waiting (MS-ROOMS-21) |
| `IncomingCallClosed` | The caller gives up, or the offer expires | One for each prompt the frontend got |
| `Connected`, `RoomJoin`, `RoomLeave` of a room | A member joins and leaves | One with the frontend and one waiting for each member and for the room (MS-ROOMS-14) |
| `Waiting`, `CallEnded` of a room | Its end by an error | One of each for a room, which only the user joins |
| `Connected`, `CallEnded` of a direct call | The peer answers or hangs up | One of each for a call. Only the user starts or accepts one |
| Chat | The peer of a call | 100 messages and 32 MiB for a call, then the call ends. The messages of earlier calls stay too, but the user has to start or accept each call |
| Video events | The peer of a call offers and stops shares | One at a time for each session goes to the frontend. Offers are refused while 64 events of all sessions together wait (MS-VIDEO-02 and MS-ROOMS-22) |
| Statistics | None | One sample for a call. The collector waits for the answer |
| Manager states | None. They follow from the user, the network or a fault of the core | The manager waits for the answer to `Starting` before it goes on |

`telepathy-cli` answers a session status, a call state and a prompt once its line is written, so
these bounds hold for its output queue too (MS-TOOLING-51).

## Older findings assessed again

| Finding | Verdict |
|---|---|
| room_controller-4 | Fixed as MS-ROOMS-05. The `start_call` half was already gone. The mitigation was weaker than recorded, see MS-ROOMS-06 |
| room-2-1 | Confirmed for a microphone error, left as it is. The driver opens a speaker inside one poll, so another `select!` arm would never run. The error ends the room when the driver returns, and a test now checks that |
| room-2-2 | Fixed as MS-ROOMS-01 |

## Candidates from the reading pass

From `glm-protocol.md`, the ones in this scope.

| Candidate | Verdict |
|---|---|
| 4, unreadable member strings | Confirmed. MS-ROOMS-07, and the repeats it mentions are MS-ROOMS-08 |
| 6, a cancelled rejoin drops the previous publication | Refuted. It needs an installed room whose slot is free. `CallSlot::abandon` leaves a room's slot alone, and `finish` removes the room before it frees the slot, so a publication never displaces one. `stop_previous` is a safeguard that cannot run |
| 7, no test for a worker panic | Confirmed. MS-ROOMS-09 |
| Weak assertion 4 | Covered by MS-ROOMS-07 |
| Weak assertion 6 | Covered by MS-ROOMS-09 |
| Weak assertion 9, `settle` with no session left | Confirmed and covered, see MS-ROOMS-10 |
| Weak assertion 12, timing after an admitted session drops at once | Confirmed and covered. `resets_retries_once_per_live_session_transition` and `reconciling_again_neither_postpones_a_redial_nor_repeats_a_rearm` check the five seconds to the millisecond |

## Mutants

cargo-mutants 27.1.0 listed 810 mutants of the base code and 812 of the code at f169ad51, among them six
in this branch's own changes to `session/` and `flutter/utils.rs`. One build for each took 20 to 50
seconds, so all that compile together were built into one binary that selects one at run time. Slow
probes in `call/slot.rs` and the media, video and Flutter tests were left out of the unit pass. The
integration pass ran, for each mutant the unit tests missed, the tests that reach it. A test counts as a
catch only if it passes twice without the mutant.

| | Base code | f169ad51 and the tests added after it |
|---|---|---|
| Caught by unit tests | 325 | 456 |
| Hung a unit test for 15 seconds, counted as caught | 30 | 32 |
| Caught by integration tests | 174 | 125 |
| Missed | 75, before the other areas' tests ran against them | 18 |
| Not compiled on this platform | 27 reached by no test, 8 of them in `runtime/mod.rs` | 13 |
| Unviable | The rest | 168 |

The base code's figures leave out the mutants that needed a build of their own.

### Per file, on the changed code

| File | Mutants | Unit tests | Integration tests | Hung | Missed | Browser code | Unviable |
|---|---|---|---|---|---|---|---|
| flutter/utils.rs | 2 | 2 | 0 | 0 | 0 | 0 | 0 |
| internal.rs | 93 | 20 | 52 | 0 | 1 | 5 | 15 |
| directory/availability.rs | 24 | 17 | 0 | 0 | 0 | 0 | 7 |
| directory/candidates.rs | 36 | 26 | 1 | 5 | 0 | 0 | 4 |
| directory/collision.rs | 6 | 5 | 0 | 0 | 1 | 0 | 0 |
| directory/continuity.rs | 63 | 52 | 0 | 5 | 1 | 0 | 5 |
| directory/mod.rs | 83 | 46 | 10 | 1 | 0 | 0 | 26 |
| directory/prompt_limit.rs | 15 | 13 | 0 | 0 | 0 | 0 | 2 |
| directory/state.rs | 100 | 82 | 0 | 2 | 0 | 0 | 16 |
| frontend_events.rs | 48 | 20 | 2 | 11 | 0 | 0 | 15 |
| room/controller.rs | 20 | 0 | 9 | 0 | 7 | 0 | 4 |
| room/join.rs | 14 | 2 | 11 | 0 | 1 | 0 | 0 |
| room/mod.rs | 4 | 1 | 0 | 1 | 0 | 0 | 2 |
| room/registry.rs | 99 | 61 | 0 | 6 | 2 | 0 | 30 |
| runtime/endpoint.rs | 6 | 2 | 2 | 0 | 0 | 0 | 2 |
| runtime/intent.rs | 75 | 46 | 6 | 1 | 0 | 0 | 22 |
| runtime/manager/iteration.rs | 23 | 0 | 15 | 0 | 3 | 0 | 5 |
| runtime/manager/mod.rs | 18 | 1 | 14 | 0 | 1 | 0 | 2 |
| runtime/mod.rs | 12 | 0 | 0 | 0 | 0 | 8 | 4 |
| runtime/peer_crypto/mod.rs | 8 | 3 | 1 | 0 | 1 | 0 | 3 |
| runtime/retry.rs | 8 | 8 | 0 | 0 | 0 | 0 | 0 |
| runtime/room_dials.rs | 51 | 47 | 0 | 0 | 0 | 0 | 4 |
| session/connect.rs | 1 | 0 | 1 | 0 | 0 | 0 | 0 |
| session/mod.rs | 2 | 2 | 0 | 0 | 0 | 0 | 0 |
| session/room_handshake.rs | 1 | 0 | 1 | 0 | 0 | 0 | 0 |
| Total | 812 | 456 | 125 | 32 | 18 | 13 | 168 |

Paths without a folder in front of them are `internal.rs` and `internal/frontend_events.rs`, and the other
folders are below `internal/`. `callbacks.rs` has no mutants. Browser code is not compiled here.

Seventeen mutants were built one at a time, because they change a constant or a condition with `let`. The
ten of the constants are caught or stop the tests from compiling. The seven others put `||` before a
`let`, which the compiler refuses.

### The 18 that are left

| Mutant | Verdict |
|---|---|
| `<` to `<=` in `should_keep_new_session` and `dial_targets` | Equivalent. A peer is never its own peer |
| `<` to `<=` in `WithdrawnOffers::record` | Equivalent. `take_unsent` checks the age again |
| `>` to `>=` before the manager's wait | Equivalent. The wait would be zero |
| The desktop `kx_groups` deleted | Equivalent as long as rustls is built with `prefer-post-quantum`, whose default list also starts with the hybrid group. The list keeps the policy apart from that feature |
| `PendingRoomJoinGuard::drop` and `abort_pending_room_joins` removed | Equivalent. A dropped sender also counts as not admitted |
| `RoomPublication::stop_previous` removed | Unreachable, see candidate 6 |
| `\|\|` to `&&` in the first two cancellation checks of `RoomController::drive` | Equivalent. The next step checks both tokens |
| `\|\|` to `&&` after the publication in `RoomJoins::join` | Equivalent for the caller. The controller has ended the room, and the wait that follows sees its token |
| `\|\|` to `&&` after the readiness wait in `join_room_with_operation` | Equivalent. A cancelled wait implies a cancelled operation, and there is no await in between |
| `\|\|` to `&&` in three cancellation checks of `serve` and `dial` | Equivalent. `mark_runtime_applied` refuses a revision that was replaced or stopped. A dial that starts after a cancellation ends at its first check, and the `Connecting` it reports comes before the drain's `Stopped`, which clears every status |
| `teardown_pending` always false or weakened, three mutants | Not forced. Each call follows a check of the same tokens, so only a hang-up between two polls of the controller tells them apart. The frontend would then get one more state of a room it has left |

### Mutants of the later fixes

Eleven changes to the first fixes of MS-ROOMS-15, 17 and 18 were built by hand, and nine were caught. A
review found two more that passed, the lost mark of MS-ROOMS-17 and the handshake of MS-ROOMS-16 without
`admission_receiver.close()`. It also found that the test for a failed dial passed without the fix.
Fourteen changes to the code after the review were built, among them those two and the attempt of a
failed dial held until its function returns, and all are caught.

The one that was left reported `Inactive` also for a session that was replaced or removed, in
`initialize_session`. bc4b006b on `codex/msc-calls` covers it with
`a_removed_contacts_session_ends_without_a_status`, as MS-CALLS-20. The test was run against this branch
too. It passes, and fails with the mutant.

## Stress and random histories

| Run | Result |
|---|---|
| Integration tests of rooms, runtime, frontend, contact removal and session lifecycle, `--stress-count 10 --retries 0 -j 4` | 10 of 10 rounds of 105 tests, 804 s |
| All integration tests at f169ad51 | 354 of 354, 247 s. The base code had 345 of 345, 304 s |
| Main suite, before the last test-only commits | 496 of 496, 45 s |
| Main suite at c905b003, retries off | 504 of 504, 23 s |
| All integration tests at c905b003, retries off | 359 of 359, 175 s |
| Integration tests in `room::`, `runtime::`, `frontend::` and `contact_removal::` at c905b003, `--stress-count 10`, retries off, `-j 6` | 10 of 10 rounds of 104 tests, 635 s |
| Random directory histories after MS-ROOMS-15, seed 5 | 20,000 histories, 51,627 starts woken, 22 s |
| System tests for rooms, restarts and shutdown at 14468489, `run-privileged.sh` | 24 of 24, 63 s |
| The same system tests at c905b003 | 24 of 24, 62 s |
| After the review, at bcd71488 with retries off: main suite | 510 of 510, 20 s |
| All integration tests | 359 of 359, 171 s |
| Integration tests in `room::`, `runtime::`, `frontend::` and `contact_removal::`, `--stress-count 10` | 10 of 10 rounds of 104 tests, 608 s |
| Unit tests of the rooms, the runtime, the frontend events and the room handshake, `--stress-count 10` | 10 of 10 rounds of 66 tests, 35 s |
| The same system tests | 24 of 24, 60 s |
| After MS-ROOMS-20 and 21, at ae3f09cf with retries off: main suite | 514 of 514, 20 s |
| All integration tests | 360 of 360, 170 s |
| All integration tests, `--stress-count 10` | 10 of 10 rounds of 360 tests, 1,735 s |
| Unit tests of the rooms, the runtime, the frontend events and the room handshake, `--stress-count 10` | 10 of 10 rounds, 38 s |
| All scenarios in `test_scenarios.py`, `run-privileged.sh` | 71 of 71, 76 s |
| After MS-ROOMS-22, on the merged code at dcbba6c9 with retries off: main suite | 683 of 683, 25 s |
| All integration tests | 395 of 395, 188 s |
| Integration tests in `media::video_sessions::`, `frontend::` and `session::`, `--stress-count 10` | 10 of 10 rounds of 52 tests, 288 s |
| Unit tests of the video, session and frontend event modules, `--stress-count 10` | 10 of 10 rounds of 135 tests, 27 s. The run before had the failure of MS-ROOMS-23 |
| Random directory histories, 120 steps each with three peers | 3,000 and 60,000 histories without a missed wake-up or a session left running. With one wake-up removed the probe failed at history 7 |
| Random scheduler histories, 400 steps each with up to 24 members, before 32018751 | 20,000 histories with 1.6 million dials, 535 s. No member starved and the limit on dials held |
| The same with the final scheduler, seeds 11 to 14 | 4 runs of 5,000 histories, 190 s each, all passed |
| `a_session_that_panics_restarts_the_manager_and_every_session` | 5 of 5 |
| `the_later_leg_of_a_rejoined_member_is_retired_once_with_its_connection` and `a_microphone_that_fails_while_a_speaker_opens_still_ends_the_room` | 20 of 20 each |
| `a_member_that_answers_after_the_user_left_ends_its_connecting_status` | 10 of 10, and 0 of 5 without the fix |
| `a_cancelled_join_returns_once_its_room_has_released_the_slot`, `a_manager_that_cannot_start_waits_longer_after_each_failure` | 10 of 10 each |

## Not covered

- What Dart keeps in its own heap for an event it has not handled, and a real app whose isolate is stopped.
- The browser build. `web_task` in `runtime/mod.rs` and the microphone check in `start_call_with_operation`
  are not compiled here, so their mutants never ran.
- The interleavings of MS-ROOMS-05 and MS-ROOMS-16 with two real clients.
- Battery use and a real mobile network for MS-ROOMS-02.
- A relay that is reached slowly during a room join, beyond what the frontend gate in MS-ROOMS-01 holds.
