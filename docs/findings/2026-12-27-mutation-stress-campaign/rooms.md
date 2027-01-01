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
| MS-ROOMS-19 | Flaky test | Low | Fixed by the calls area | A session test takes a log line for the end of a session |
| MS-ROOMS-20 | Growth | Medium | Fixed | A contact that reconnects again and again fills the memory while the frontend answers nothing |
| MS-ROOMS-21 | Growth | Medium | Fixed | So does a contact that calls again and again, with up to 4 MiB for each call |
| MS-ROOMS-22 | Growth | Low | Fixed | Each session of a call had its own limit of video events that wait for the frontend |
| MS-ROOMS-23 | Flaky test | Low | Fixed, cause suspected | The video transport tests connect over every network of the machine |
| MS-ROOMS-24 | Bug | Medium | Fixed | An audio driver that panics in a room keeps the call slot taken until the app is restarted |
| MS-ROOMS-25 | Bug | Medium | Fixed | So does one that panics as a direct call opens its devices |
| MS-ROOMS-26 | Flaky test | Low | Fixed | A test of a cancelled join waits for a status that another one can overtake |
| MS-ROOMS-27 | Bug | Medium | Fixed | A member that gives up before the answer to its offer arrives stays on the list and cannot join again |
| MS-ROOMS-28 | Bug | Medium | Fixed | Over a relay that limits the app, as the public ones do, the sound of a room arrives later and later |
| MS-ROOMS-29 | Flaky test | Low | Fixed | A peer dials a port that the app had before a restart, and another test answers there |
| MS-ROOMS-30 | Bug | Medium | Fixed | A discovery server that does not answer keeps a contact connecting until the app restarts |
| MS-ROOMS-31 | Security | Medium | Fixed | A discovery server that redirects to HTTP makes the app show Peer IDs to the network |
| MS-ROOMS-32 | Security | Medium | Fixed | A contact with a public HTTP relay makes the app show both Peer IDs to the network |
| MS-ROOMS-33 | Bug | Medium | Fixed | A discovery server that does not answer once stops the app from publishing its address |
| MS-ROOMS-34 | Security | Low | Fixed | The app reads an answer of any size from the discovery server |
| MS-ROOMS-35 | Security | Low | Fixed | A password in the URL of a relay is published for everyone who knows the Peer ID |
| MS-ROOMS-36 | Bug | Low | Fixed | With a slash at the end of the PKARR URL no contact is found |
| MS-ROOMS-37 | Bug | High | Fixed | A browser and an installed app never meet in a room |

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

**Fix.** d1e17dbd, by the calls area. The session logs `session_flushing` once it has marked itself as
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

### MS-ROOMS-24 and MS-ROOMS-25: a driver that panics keeps the call slot

**Location.** `RoomController::run` in `room/controller.rs`, `DirectCalls::call_handshake` in
`call/controller/mod.rs`.

**Mechanism.** The room controller opens the microphone and the speakers on its own task, and released the
slot after its loop had returned. A panic of the driver skipped that. A direct call opens its devices on
its session's task, when the call is already active. The panic restarts the manager, whose drain leaves
active calls to their controllers.

**Effect.** The room or call stays on screen, a hang-up runs into its time limit, and every later call or
room is refused as already active. Whether a real driver panics while it opens a device is not known. The
panic of a device query was already tested, and it frees the slot.

**Reproduction.** The two `a_driver_that_panics_on_` tests in `room/controller.rs` found the slot taken.
`a_driver_that_panics_on_the_speaker_ends_the_call_and_the_next_one_connects` in
`runtime/manager_states.rs` waited 60 seconds for the end of the call between two real clients.

**Fix.** dd34a8fb and 7a067631. Both catch the panic and release the slot, and the user reads "The call ended
unexpectedly". A room then cleans up as after any other end. A direct call lets the panic go on, so the
manager still restarts. The web build aborts on a panic and is unchanged.
[Write-up](../../solutions/runtime-errors/audio-driver-panic-keeps-the-call-slot-2026-12-28.md).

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

### MS-ROOMS-26: a status that is overtaken before the test looks

`room::lifecycle::cancelled_room_join_while_queuing_members_resolves_and_tears_down` ran into its
limit of 60 seconds in the first integration run on macOS, 1 of 429 tests. It is not specific to
macOS. On Linux, with three copies on one core and a load of 85, 1 of 45 runs hung, and 1 of 10 with
a pause of 0.3 s before the test looks at the status.

The test parks the delivery of the member's `Connecting` and waits until `Connecting` is the member's
status. The member had no address, so its dial failed at once, and `Inactive` waited behind the
parked delivery. The room's `Waiting` hands over all statuses that wait, so `Inactive` could arrive
before the test looked, if the dial had failed before the room announced itself. Every later
`Connecting` then stayed behind the parked one.

The member now has a socket that never answers, which leaves the dial open as the test describes it.
0 of 120 runs hung under the same load, 0 of 10 with the pause and 0 of 10 on the Mac. Fixed in
`236150d1`.

### MS-ROOMS-27: a member that withdrew its offer is locked out

**Mechanism.** A room answers a member's offer and lets the member in at once. If the member stops waiting
before the answer reaches it, it sends `Withdraw`. A direct call ends on the withdrawal of the offer it
accepted. `room_handshake` did not know which offer it had accepted and read the message as an unexpected
one. The member stayed on the list, and its next offers were unexpected messages too.

**Trigger.** An answer that takes longer than the twelve seconds an offer waits, or a member that leaves
meanwhile. MS-ROOMS-28 delays answers by that much.

**Seen** in the iOS Simulator on 2026-12-29. The app showed 3/3 online while one of the two peers offered
the room for more than six minutes without an answer.

**Reproduction.** `a_member_that_withdraws_an_accepted_offer_leaves_and_can_join_again`, with a scripted
peer. The room never reported its departure.

**Fix.** `a567e6cc`. The withdrawal of the accepted offer ends the member's leg, and its next offer is
answered. That of another offer changes nothing.

### MS-ROOMS-28: the sound of a room arrives later and later over the relay

**What was seen.** The macOS app was in a room with two peers, both connected through the public relay
`usw1-1`, and sent a tone. It was muted, and the time until each peer had heard the last of the tone was
measured on 2026-12-30.

| | After 15 s of sound | After 75 s |
|---|---|---|
| A room with two relayed peers | 8.2 s at both | 16.7 s at both |
| A direct call with one relayed peer | 0.2 s | 0.2 s |

Everything the app sends to these peers waits as long. With the tone, a member that came back got its answer
after 4.4, 3.4, 8.1 and 11.3 s and then not within 12 s. Muted it took 0.2 s five times out of five. The iOS
app did the same.

**Location.** `RuntimeIntent::setup_endpoint` in `runtime/endpoint.rs`, which left QUIC's transport at its
defaults.

**Mechanism.** The app uploads the sound once for each member, about 35 kB/s for each. The public relays
[limit what an endpoint may send](https://docs.iroh.computer/relays/rate-limiting) and do not publish the rate.
A probe on Linux sent sound to two members over `usw1-1`. The relay reported `RateLimited` within two seconds
and passed on about 70 of 100 frames a second to each, which is about 50 kB/s in all. A relay reads a limited
connection more slowly and drops nothing. Cubic reacts only to loss, so its window kept growing.

**Where it waits.** The probe used the room's own sending code, an `iroh-relay` in the process and endpoints
without an address of their own. The sound waits in the TCP connection to the relay. QUIC's round trip grew
with the age of the sound, no packet was lost, and iroh's queue in front of the relay never filled. With two
and three members the datagram buffer was almost empty. With five it held a fifth to a quarter of the delay.

| Before the fix | Limit | Age of the sound |
|---|---|---|
| Direct call, rooms with 2 and 5 members | None | 1 ms |
| Direct call | 60 kB/s | 1 ms |
| Direct call without the codec, 960-byte frames | 50 kB/s | 30 s after a minute |
| Room with 2, 3 and 5 members | 60 kB/s | 4.3, 11.9 and 18.4 s after 30 s |
| Room with 2 members | `usw1-1` | 9.2 s after 30 s |

**Fix.** `462a8aa1`, and `8f998606` and `364d3605` after its reviews.
[Write-up](../../solutions/runtime-errors/relay-rate-limit-delays-room-sound-2026-12-30.md). Once a relay has told
this endpoint that it is limited, two things apply on relayed paths. Nothing changes on the wire.

- **The congestion window** is kept so small that a packet waits about 150 ms. All connections of the endpoint
  adjust it at the same time, every 200 ms, from the mean round trip since the last time.
- **The audio sender** leaves a frame out when more sound waits in the datagram buffer than the path takes in
  100 ms.

**With the fix.** A probe sent 290-byte frames, 100 a second, to members behind one relay for 60 seconds, with the
room's own sending code, at `8f998606`. The relay ran in the process with a limit of 50 kB/s, except for `usw1-1`.
The figures are from the fifteenth second on.

| Members, round trip without a queue | Frames a second for each | Fairness | Age of the sound, median | 95% below | Oldest |
|---|---|---|---|---|---|
| 2, 40 ms | 75, 73 | 1.00 | 0.20 s | 0.41 s | 0.68 s |
| 3, 40 ms | 51, 52, 53 | 1.00 | 0.24 s | 0.45 s | 0.85 s |
| 3, 1 ms | 53, 52, 50 | 1.00 | 0.24 s | 0.44 s | 0.74 s |
| 5, 40 ms | 32, 32, 29, 36, 30 | 0.99 | 0.27 to 0.32 s | 0.65 s | 0.92 s |
| 3, 40 ms, the third 15 s later | 55, 52, 47 | 1.00 | 0.24 s | 0.46 s | 0.76 s |
| 2, 20 and 200 ms | 80, 68 | 0.99 | 0.15 and 0.31 s | 0.50 s | 0.75 s |
| 3, 20, 100 and 250 ms | 67, 57, 27 | 0.90 | 0.17 to 0.45 s | 0.72 s | 1.17 s |
| 5, 20 to 300 ms | 50, 42, 28, 23, 14 | 0.85 | 0.23 to 0.63 s | 1.08 s | 1.38 s |
| 2 over `usw1-1` | 76, 72 | 1.00 | 0.20 s | 0.39 s | 0.58 s |
| 3 over `usw1-1` | 47, 50, 56 | 0.99 | 0.25 s | 0.45 s | 0.86 s |
| 2, 40 ms, codec off (960-byte frames) | 24, 25 | 1.00 | 0.27 s | 0.46 s | 0.64 s |
| Direct call, codec off | 48 | | 0.25 s | 0.41 s | 0.45 s |

Fairness is Jain's index, which is 1.00 for equal shares. In the first three seconds the sound gets up to 0.6 s
old with two members, 1.2 s with three and 1.5 s with five, until the window has shrunk. In rooms of unequal
round trips and without the codec it got up to 2.3 s old. A message to a member and back took up to 12.2 s
before, and with members of the same round trip up to 0.7 s with the fix.

**What the reviews changed.**

- `462a8aa1` cut the datagram buffer of every connection to 8 KiB. On a direct path that lost sound in a burst. Of
  20 frames without the codec it kept 8. The buffer has noq's size again, and only the sender of a limited
  connection drops sound. `a_burst_of_sound_arrives_whole_on_a_direct_path` guards it.
- Each connection adjusted its window once in its own round trip. The queue swings, and a connection that always
  met its peaks yielded to the others. One of three equal members got 28 frames a second for the whole run and
  the others about 65. With the common times they get the same.
- The review proposed to grow by two packets each time. With three and five members the relay's queue then swung
  up to a second. One packet keeps the shares equal and 95% of the sound below 0.45 and 0.65 s. Half a packet and
  less was unfair again.
- The sender waits for 100 ms of sound and not for the 250 ms first planned. It leaves out the new frame, so what
  waits takes longer to leave when the window shrinks. With 250 ms, counted at the rate of the moment, the median
  age was 0.5 s with three members and 0.9 s with five.
- `364d3605`: a pause without acknowledgements counted as one step, so too much sound could wait after it. The
  bytes are now divided by the steps that have passed.

**Reproduction.** `a_relay_that_limits_the_app_delays_neither_the_sound_nor_the_answers_of_a_room`. After eight
seconds of sound a member that came back got its answer after 2.9 s without the fix and after 0.2 s with it.

**What is left.**

- The room still sends more than the relay takes, and the listener hears gaps. More needs relays without this limit,
  which is [#202](https://github.com/chanderlud/telepathy/issues/202), or a lower bitrate in large rooms.
- A member with a much longer round trip than the others gets less.
- iroh counts the notice once for a relay connection and never takes it back. After one notice the limit can apply
  on every relayed path of the endpoint, through any relay, until the endpoint is closed. It does so only while
  the queue is too long, so a relay without a limit is not slowed down by it. A path whose round trip rises for
  good is slow for about two seconds.
- The notice needs a relay with iroh-relay 1.1.0 or later. Behind an older one the window stays as it was.

**Screen share.** The probe also wrote a stream of 4 Mbit/s to one member, as a screen share does, for a minute.
At 50 kB/s the sound now goes first, and the share gets what is left.

| | Share before | Share with the fix | Sound before | Sound with the fix |
|---|---|---|---|---|
| Direct call, 50 kB/s | 33 kB/s | 18 kB/s | Up to 30 s old, 50 frames a second | Up to 0.4 s old, 99 frames a second |
| Room with 2 members, 50 kB/s | 19 kB/s | 7 kB/s | Up to 32 s old, 50 and 46 frames a second | Up to 0.7 s old, 73 and 60 frames a second |
| Room with 2 members, no limit | 500 kB/s | 500 kB/s | 0.02 s old, all frames | The same |

A share needs about 500 kB/s, so none of the limited ones was usable.

**Mutants.** 33 changes to the fix were built by hand and 32 are caught. The one that is left lets Cubic grow
while its window is not in use. Only noq can build the round-trip estimator that this code takes, so no unit
test reaches it.

**On macOS 27.3.1 and in the iOS Simulator**, iOS 27.3, on 2026-12-30 at `8f998606`, before the last change to the
bound on waiting sound. The first measurement was repeated with the same tone, two CLI peers on Linux and `usw1-1`.
The build logs its audio devices and puts the tone in the place of the microphone.

| Last of the tone after the mute | macOS | iOS Simulator |
|---|---|---|
| Room with two relayed peers, after 15 s of sound | 0.28 and 0.32 s | 0.42 and 0.24 s |
| The same, after 75 s | 0.54 and 0.47 s | 0.38 and 0.40 s |
| Direct call with one relayed peer, after 15 s | 0.31 s | 0.31 s |
| The same, after 75 s | 0.27 s | 0.38 s |
| A member that comes back while the tone plays, six times | Its answer after 0.19 s each time | After 0.19 to 0.23 s |

**Not covered.** The real video pipeline over a limited relay, and an iPhone. The browser build was only compiled.

### MS-ROOMS-29: a stranger on the port from before a restart

**What was seen.** `a_second_restart_repeats_a_hang_up_of_the_second_iteration` failed once in 3,940 test
runs. After the second restart the scripted peer did not connect within 15 seconds. The manager logged one
handshake that timed out and two packets with "authentication failed".

**Mechanism.** Each restart binds a new port. iroh sends the first packet of a connection to every address
it knows for the peer, and noq takes over the connection ID of the server that answers first. If a server
of someone else has the old port and is first, the client follows it. The key of that server is wrong, so
the attempt fails, or it hangs. The app got the first packet too, so its handshake waits for the rest. What
the client then sends to the app carries the ID of the other server, and the app cannot decrypt it.

**Who remembers the old port.**

- The address lookup that the tests share. `setup_endpoint` added the new address to the old ones.
- The iroh endpoint of the peer, for 60 seconds after its last use.

**Reproduction.** An iroh endpoint with another key was bound to the port that the app had before its
restart.

| Setup | Connected |
|---|---|
| Two plain endpoints, no stranger, or one that never answers | 40 of 40 each |
| The same, a stranger that accepts connections | 6 of 40, 30 hung and 4 failed |
| The app after one restart | 0 of 12, 8 hung and 4 failed |
| The same with only the new address in the lookup | 0 of 12, the peer's endpoint still knew the old one |
| The same with a new endpoint for the peer as well | 12 of 12 |
| With both fixes, the stranger on the address of another test process | 12 of 12 |

The hanging attempts left the same lines in the log of the app. That another test had the port in the failed
run is inferred. The log does not show it. Six tests run at a time on `127.0.0.1`, and each binds several
ports.

**Fix.**

- `85f01893`: the app replaces its address in the lookup. Only the tests configure such a lookup.
  `a_peer_that_looks_the_app_up_after_a_restart_finds_only_its_new_address` failed 5 of 5 times without it.
- `9162b5d7`: each process of the core integration tests uses a loopback address of its own, from its
  process ID. No other test can get a port there. macOS has only `127.0.0.1`, so there the
  second cause is left.

**In the app (open).** This is how iroh 1.6.0 and noq 1.6.0 work, so a contact that restarts can meet the
same if within a minute someone else gets its old address and port and runs a server that speaks this
protocol. That server cannot pass for the contact, because its key is checked. Read in `open_session` and
not run: an attempt that fails is repeated up to four times. One that hangs until QUIC gives it up is not,
and the contact then shows as offline until it is started again or connects itself. A room dials it again.

## Contact lookups over HTTPS (#220)

#220 (`86808136`) looks contacts up on a PKARR server over HTTPS and requires HTTPS for public servers. The
Rust side was audited on the merged code at `96d9b0e4`. GLM reviewed the same code and found 31, 32 and 34
independently, as GLM-220-01 to 03.

iroh's PKARR client has no setting for a time limit, for redirects or for the size of an answer. Native
builds now use a client of their own in `runtime/endpoint/discovery.rs`, with the same servers and the same
signed records. One client was the smallest change that closes 30, 31, 33 and 34, because the publisher has
the same gaps as the lookup. It needs no new package, only two that iroh already brings.
[Write-up](../../solutions/runtime-errors/discovery-server-that-hangs-or-redirects-2026-12-30.md).

Unlike iroh's client it takes no proxy from the endpoint and leaves out the user data of a record. The app
sets neither.

### MS-ROOMS-30: a lookup that never ends

iroh runs one lookup for each contact, and every dial to the contact waits for it. A server that took the
request and said nothing kept the first dial waiting past 40 s. After it had recovered, a second dial sent
no request and waited as well. The contact showed as connecting until the app restarted. An answer now has
ten seconds, and the next dial asks again. `919b334c`,
`a_contact_can_be_dialed_again_after_the_server_did_not_answer`.

### MS-ROOMS-31: a redirect to HTTP

The app followed 301, 302, 307 and 308 from HTTPS to HTTP. The request for a contact showed the contact's
Peer ID, and the request that publishes showed the app's own, with its relay. It takes a server that is set
up wrongly or means harm. Now a redirect is followed from HTTPS to HTTPS only. Those are kept because
self-hosted servers may rely on them and they show nothing to the network. `919b334c`,
`nothing_is_sent_over_plain_http_when_the_server_redirects_there`.

### MS-ROOMS-32: the relay of a contact

A contact's record names its relay, and iroh connects to any relay. For a public `http://` relay the app
sent its own Peer ID and the contact's in the clear, although its own settings refuse such a relay. In a
capture on loopback both were in the first 10 kB, in WebSocket frames whose mask stands in front of them.
Calls stay encrypted.

The app now leaves out of a record every relay that the settings would refuse, and keeps the rest.
`d0a8c009`, `a_contacts_relay_is_used_only_if_the_user_could_choose_it`. iroh learns the relay of a contact
only from the address given to `connect`, which is always a Peer ID here, from the lookup, and from the
relay that an open connection already uses, which came from one of the other two or is the app's own. So the
lookup is the only place for the rule.

**What the user sees.** This concerns contacts with an old version and a public HTTP relay of their own. A
version with #220 no longer starts with such a relay and takes another valid or the default one.

| | Before | After |
|---|---|---|
| The app dials the contact, at its start, from the contact list or in a room | Connects over the contact's relay, unencrypted at that level, and then directly if possible | Finds no address. The contact shows as offline |
| The contact dials the app | Connects over the app's own relay | The same. Calls work both ways while this session lasts |
| The way out | | The contact updates or takes an HTTPS relay |

The records of the released versions 2.9 to 2.11 hold only the relay, no direct address, because iroh
publishes no other by default. So such a contact is **not** reachable directly by a lookup. Whether the two
meet depends on the contact dialing, which it does when it starts.

### MS-ROOMS-33: a publisher that stops

The publisher waited for its answer without a limit too. After one request that was not answered, none
followed within 45 s, and nothing would have ended the wait while the connection stayed open. Contacts
would then find an old relay, or none. It now gives up after ten seconds and tries again after one second, then two and so on, up to five minutes.
`919b334c`, `the_address_is_published_again_after_a_failure_and_from_time_to_time`.

### MS-ROOMS-34: an answer of any size

An answer of 1 GiB was read to its end and took 2.7 GB of memory. A record has at most 1,104 bytes. The app
stops after that. `919b334c`, `an_answer_longer_than_any_record_is_not_read_to_its_end`.

### MS-ROOMS-35 and MS-ROOMS-36: two URLs

A relay URL such as `https://user:password@relay.example` was accepted. iroh sends neither to the relay, but
the app publishes the URL. Both are now removed from the URLs of relays and kept for the PKARR server,
which gets them. `https://example.org/pkarr/` led to requests for `/pkarr//<Peer ID>`. The slash is now
removed. Both in `3f1d9256`.

### The URL policy against odd input

66 inputs, among them octal, hex and short IPv4 forms, IPv4-mapped and NAT64 IPv6, zone IDs, punycode, wide
characters, user names, backslashes, control characters, ports 0 and 65536 and 5 MB of path. No public host
was accepted over HTTP. The app connects with the URL that was checked, so no second parser can read it
differently. `localhost` is answered without DNS.

### A server against the lookup and the manager

| Case | Result |
|---|---|
| Garbage, an empty or cut answer, 404, 500, no HTTP, a changed record, the record of another peer | The lookup fails, and the app says so |
| An older record that the contact signed | Used. A server can always hold back the newer one |
| Shutdown or a closed endpoint during a lookup and a publish | Returns at once, and both requests end |
| Another server saved while the old one is silent | The contact is looked up on the new one within the second |
| Other settings saved while the relay is silent | Applied at once |

### Mutants

cargo-mutants on the changed functions, with the unit tests of the endpoint and the settings:

| Files | Mutants | Caught | Unviable | Left |
|---|---|---|---|---|
| `types.rs`, `endpoint.rs`, `endpoint/discovery.rs` | 64 | 34 | 23 | 7 |
| `telepathy-cli` `parse_args` and `run_with_host` | 20 | 19 | 1 | 0 |

The seven that are left:

| Mutant | Why |
|---|---|
| `setup_endpoint` returns nothing, or closes an endpoint that is online | Both are caught by the integration tests |
| `add_discovery` of the browser build | Not compiled here |
| The time until the address is published again is 65 s, not 5 minutes | The test takes the constant as it is |
| `>` to `>=` at the size of the largest record | Equivalent. A record in an answer lacks the 32 bytes of the key |
| `<` to `<=` at the relays left out | Equivalent for the user. The log then blames a relay for an empty record |
| `residual_bits` in `CodecConfig` | Not part of #220, and the filter leaves out its tests |

48 more by hand, as branches in one build, for what it cannot reach. "Before" are the tests at `96d9b0e4`.

| Mutant | Before | Now | Test that fails, or why none does |
|---|---|---|---|
| 9301, client: a redirect from HTTPS may lead to HTTP | missed | caught | `runtime::endpoint::discovery::tests::nothing_is_sent_over_plain_http_when_the_server_redirects_there` |
| 9302, client: a server reached over HTTP may redirect | unreached | caught | `runtime::endpoint::discovery::tests::a_redirect_is_followed_only_from_https_to_https` |
| 9303, client: no HTTPS redirect is followed | missed | caught | `runtime::endpoint::discovery::tests::a_redirect_is_followed_only_from_https_to_https` |
| 9304, client: no time limit | missed | caught | `runtime::endpoint::discovery::tests::a_contact_can_be_dialed_again_after_the_server_did_not_answer` |
| 9305, client: asks the system for server names, not the endpoint's resolver | missed | caught | `runtime::endpoint::discovery::tests::the_default_server_is_reached_over_https_and_dns_hears_only_its_name` |
| 9306, default: n0's staging server | missed | caught | `runtime::endpoint::discovery::tests::the_default_server_is_reached_over_https_and_dns_hears_only_its_name` |
| 9307, publish: direct addresses are published too | missed | caught | `runtime::endpoint::discovery::tests::the_address_is_published_again_after_a_failure_and_from_time_to_time` |
| 9308, publish: goes on after the endpoint is closed | missed | caught | `runtime::endpoint::discovery::tests::a_closed_endpoint_leaves_no_request_behind` |
| 9309, publish: the new address is not taken over | missed | caught | `runtime::endpoint::discovery::tests::a_closed_endpoint_leaves_no_request_behind` |
| 9310, lookup: an answer of any length is read | missed | caught | `runtime::endpoint::discovery::tests::an_answer_longer_than_any_record_is_not_read_to_its_end` |
| 9311, lookup and publish: any status counts as success | missed | caught | `runtime::endpoint::discovery::tests::a_redirect_is_followed_only_from_https_to_https` |
| 9312, errors: name the URL with the Peer ID | missed | caught | `runtime::endpoint::discovery::tests::a_failed_lookup_does_not_name_the_contact_in_its_reason` |
| 9313, lookup: a relay the policy refuses is kept | missed | caught | `runtime::endpoint::discovery::tests::a_contacts_relay_is_used_only_if_the_user_could_choose_it` |
| 9314, lookup: a contact left without an address is no error of its own | unreached | caught | `runtime::endpoint::discovery::tests::a_contacts_relay_is_used_only_if_the_user_could_choose_it` |
| 9315, lookup: direct addresses are left out too | unreached | caught | `runtime::endpoint::discovery::tests::a_contacts_relay_is_used_only_if_the_user_could_choose_it` |
| 9316, publish: a failure waits for the whole interval | missed | caught | `runtime::endpoint::discovery::tests::nothing_is_sent_over_plain_http_when_the_server_redirects_there` |
| 9317, publish: retries do not slow down | missed | caught | `runtime::endpoint::discovery::tests::the_address_is_published_again_after_a_failure_and_from_time_to_time` |
| 9318, publish: a success does not reset the pause | unreached | caught | `runtime::endpoint::discovery::tests::the_address_is_published_again_after_a_failure_and_from_time_to_time` |
| 9319, publish: a change waits for the timer | missed | caught | `runtime::endpoint::discovery::tests::the_address_is_published_again_after_a_failure_and_from_time_to_time` |
| 9320, publish: never again without a change | missed | caught | `runtime::endpoint::discovery::tests::the_address_is_published_again_after_a_failure_and_from_time_to_time` |
| 9321, publish: the current address is seen as new again | missed | missed | near equivalent: the first address can be sent twice in a row |
| 9331, endpoint: the user's PKARR server is ignored | caught | caught | `runtime::endpoint::tests::https_discovery_reads_existing_pkarr_records_and_never_falls_back_to_dns` |
| 9332, endpoint: no discovery at all | caught | caught | `runtime::endpoint::tests::https_discovery_reads_existing_pkarr_records_and_never_falls_back_to_dns` |
| 9333, endpoint: a configured lookup is used beside the PKARR server | missed | caught | `runtime::endpoint::discovery::tests::a_configured_lookup_replaces_the_server` |
| 9334, endpoint: a configured lookup is ignored | caught | caught | `room::lifecycle::a_member_that_answers_after_the_user_left_ends_its_connecting_status` |
| 9335, endpoint: iroh's own IP transports stay beside the bind addresses | caught | caught | `room::limited_relay::a_relay_that_limits_the_app_delays_neither_the_sound_nor_the_answers_of_a_room` |
| 9336, endpoint: the key exchange of a peer is not checked | caught | caught | `session::peer_crypto::classical_peer_is_rejected_in_both_roles_over_classical_relay` |
| 9337, endpoint: the listen port is ignored | caught | caught | `runtime::readiness::restart_manager_returns_setup_failure_when_endpoint_cannot_bind` |
| 9338, endpoint: the user's relays are ignored | caught | caught | `runtime::endpoint::tests::https_discovery_reads_existing_pkarr_records_and_never_falls_back_to_dns` |
| 9339, endpoint: an older relay handshake is accepted | caught | caught | `runtime::endpoint::tests::relay_without_the_url_bound_handshake_is_refused_with_its_reason` |
| 9340, endpoint: without relays by default | missed | caught | `runtime::endpoint::tests::the_default_settings_use_the_default_relays` |
| 9341, endpoint: the TLS configuration is ignored | caught | caught | `call::lifecycle::cancelled_start_call_before_acquisition_leaves_slot_idle` |
| 9342, endpoint: runs without the relay window | caught | caught | `room::limited_relay::a_relay_that_limits_the_app_delays_neither_the_sound_nor_the_answers_of_a_room` |
| 9343, endpoint: the relay window does not hear of the relay's limit | caught | caught | `room::limited_relay::a_relay_that_limits_the_app_delays_neither_the_sound_nor_the_answers_of_a_room` |
| 9344, endpoint: a closed setup leaves the endpoint open | missed | missed | equivalent for the user: dropping the endpoint closes its sockets too, only without a goodbye to the relay |
| 9351, setup: a shutdown while the frontend hears Starting is ignored | caught | caught | `runtime::manager_states::race_state_lifecycle_shutdown_interrupting_setup_parks_on_stopped_callback` |
| 9352, setup: a restart while the frontend hears Starting is ignored | caught | caught | `runtime::readiness::restart_manager_returns_stopped_when_shutdown_interrupts_setup` |
| 9353, setup: a shutdown while the socket is bound is ignored | missed | missed | equivalent: binding a socket does not wait, and the next step looks for the shutdown |
| 9354, setup: a restart while the socket is bound is ignored | missed | missed | equivalent for the same reason |
| 9355, setup: a shutdown while it connects to a relay is ignored | caught | caught | `runtime::network_settings::network_settings_that_cannot_connect_are_kept_and_say_why` |
| 9356, setup: a restart while it connects to a relay is ignored | missed | caught | `runtime::network_settings::settings_saved_while_the_relay_is_silent_are_applied_at_once` |
| 9357, relay wait: a relay that comes up later is not seen | caught | caught | `blocking::blocking_a_member_during_the_join_cancels_it` |
| 9358, relay wait: it ends at the deadline without a failure | caught | caught | `runtime::endpoint::tests::relay_that_is_only_slow_brings_the_endpoint_online_after_the_deadline` |
| 9359, relay wait: it never ends | caught | caught | `runtime::endpoint::tests::relay_without_the_url_bound_handshake_is_refused_with_its_reason` |
| 9361, settings: the relay's user name is kept | missed | caught | `types::tests::a_password_in_a_url_is_kept_for_discovery_and_never_for_a_relay` |
| 9362, settings: the relay's password is kept | missed | caught | `types::tests::a_password_in_a_url_is_kept_for_discovery_and_never_for_a_relay` |
| 9363, settings: the slash after the PKARR path is kept | missed | caught | `types::tests::a_slash_at_the_end_of_the_discovery_path_makes_no_difference` |
| 9364, settings: a relay map is not checked | caught | caught | `types::tests::a_relay_map_cannot_introduce_a_public_http_server` |

### Left open

- **The browser build** still uses iroh's client. A page over HTTPS cannot send a plain request, except to
  its own computer, so 31 and 32 do not apply there. For 30, 33 and 34 it depends on the limits of the
  browser. This was read, not run.
- **A private HTTP relay of a contact**, such as `http://192.168.1.7`, is allowed like the user's own. The
  address then means a device in the user's network, and the app sends it both Peer IDs. The system tests
  need such relays, and `PRIVACY.md` names the case. Whether to allow only those that the user has
  configured is a decision for the owners.
- **A check for login pages.** When UDP does not work, iroh sends `GET http://<relay>/generate_204` in the
  clear, also for an HTTPS relay. It names the relay and no Peer ID. This was read, not run.
- **Android** (GLM-220-05). `ndk_context` ends the app if another library sets the context first. None in
  the build does. `android.rs` was only compiled here.

## Rooms between the browser and the installed apps

### MS-ROOMS-37: a browser and an installed app never meet in a room

Found while testing that a closed tab leaves its room. The CLI refused every offer of the browser with
`room_call_rejected_not_in_room`, and both sides stayed at "Waiting for peers". Calls between them worked.

**Mechanism.** `room_hash` names a room by its members. It hashed each key with `Hash`, which writes the
length of a slice as a `usize`. That has 32 bits in the browser and 64 in the installed apps. The hash in
the browser's offer was the one computed with a length of four bytes. Two browsers agreed with each other.

**Fix.** `ab2eec62` writes the length in 64 bits everywhere, so the value of released apps stays
(`the_hash_of_a_room_stays_what_other_versions_compute`). The app computes the ID of a stored room when it
loads, so rooms stored in a browser work at once. `test_closing_the_tab_leaves_a_room` joins a room with a
browser and the CLI.

A page that was opened before the update and one opened after it do not meet either, until the older one is
loaded again.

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
`initialize_session`. bc4b006b, by the calls area, covers it with
`a_removed_contacts_session_ends_without_a_status`, as MS-CALLS-20. The test was run against this branch
too. It passes, and fails with the mutant.

## Bodies of `select!` and line coverage

cargo-mutants does not look into macros. A coverage run of the merged code at 75c4b004 showed what no test
reached in five files. This is the count of production lines that no test runs. The second run had the unit
and integration tests of the core, without the other packages.

| File | Before | Now |
|---|---|---|
| room/controller.rs | 90 of 441 | 50 of 435 |
| room/join.rs | 14 of 159 | 5 of 159 |
| runtime/manager/iteration.rs | 18 of 241 | 3 of 241 |
| internal.rs | 12 of 418 | 10 of 418 |
| frontend_events.rs | 9 of 402 | 3 of 396 |

2ccfa4a8 removed code that cannot run. The controller holds a sender of its own stream errors, so it never
sees that channel close. A leg that is refused reads no controls, so the goodbye sent to it reached nobody.
Two conversions in `frontend_events.rs` had no caller.

These lines are left:

| Lines | Why |
|---|---|
| Controller: the errors of `retire_leg`, the join errors and time limits in the cleanup, the end of the microphone's task | They need a panic or a hang in the core's own I/O tasks. A driver that fails or panics reports a stream error first. The unit tests of `join_room_io_tasks_bounded` cover the panic and the time limit themselves |
| Controller: the closed room channel | Cannot run, see 9143 |
| Controller: `teardown_pending` before a state, the `end_call` signal by itself | A hang-up sets a token and a signal, one right after the other. These lines run only when the controller looks between the two or between two of its own checks |
| Controller: `Ok(false)` after a completion, `deref` | The leg was looked up just before. `DerefMut` requires `deref`, which nothing calls |
| `join.rs` and `internal.rs`: a cancellation right after the publication, the readiness wait, the directory's answer or the audio test's slot | There is no await in between, so only another thread can cancel there. The next wait sees the same token |
| `internal.rs`: `end_call` that finds nothing to end | A room or test that ends between two lookups. It only logs |
| `internal.rs`: a second audio test while one is registered | The campaign's run covered it, with packages that the second run left out |
| `internal.rs` and `iteration.rs`: log lines and their fields, closing braces | Only log |
| `frontend_events.rs`: an answer for an unknown subject | A subject is forgotten only with its last answer |
| `frontend_events.rs`: two lines of `Heard` | Test code |

75 changes to the `select!` bodies of these files were written by hand, as branches in one build, and run
against the tests that reach them. "Before" is the result with the tests of 75c4b004, on the changed code.
They caught 36, missed 31 and did not reach 8. The tests now catch 58. Of the other 17, ten change
nothing that anyone could see, two cannot run, and five were not forced.

| Mutant | Before | Now | Test that fails, or why none does |
|---|---|---|---|
| 9101, microphone: a hang-up while it opens is ignored | missed | missed | equivalent: the microphone opens without a wait, and the next step looks for the hang-up |
| 9102, microphone: a cancelled join while it opens is ignored | missed | missed | equivalent for the same reason |
| 9103, publication: a hang-up while waiting for it is ignored | missed | missed | equivalent: before the publication a room can only be cancelled, not hung up |
| 9104, publication: a cancelled join while waiting for it is ignored | missed | missed | equivalent: a cancelled join drops the publication, which ends the wait too |
| 9105, publication: a join that was dropped counts as published | missed | missed | equivalent: a join that drops the publication has cancelled the room, which the next check sees |
| 9106, room: a hang-up is ignored | missed | missed | equivalent: every hang-up also sends the signal of 9139 |
| 9107, room: a cancelled join is ignored once the room is open | caught | caught | `room::lifecycle::cancelled_room_join_while_queuing_members_resolves_and_tears_down` |
| 9108, stream error: one of a speaker that was given up ends the room | missed | caught | `room::controller::tests::a_speaker_that_fails_while_its_member_leaves_keeps_the_room_open` |
| 9109, stream error: no member gets a goodbye | missed | caught | `room::controller::tests::a_speaker_that_fails_ends_the_room_for_every_member` |
| 9110, stream error: a goodbye that cannot be delivered stops the others | unreached | caught | `room::controller::tests::a_speaker_that_fails_ends_the_room_for_every_member` |
| 9111, stream error: the user is not told | caught | caught | `frontend::parked_callbacks::race_audit_room_media_shutdown_pinned_by_parked_room_call_ended` |
| 9112, join: a session that was replaced before the join is let in | missed | caught | `room::controller::tests::a_join_on_an_outdated_session_opens_no_speaker` |
| 9113, join: a second join on an installed connection is let in | caught | caught | `room::controller::tests::an_admission_that_nobody_takes_leaves_the_room_as_it_was` |
| 9114, speaker: a hang-up while it waits to open is ignored | missed | caught | `room::controller::tests::a_room_ends_while_a_speaker_still_waits_to_open` |
| 9115, speaker: a cancelled join while it waits to open is ignored | missed | caught | `room::controller::tests::a_room_ends_while_a_speaker_still_waits_to_open` |
| 9116, speaker: when it cannot open, the other members get no goodbye | unreached | caught | `room::controller::tests::a_member_whose_speaker_cannot_open_ends_the_room_for_the_others` |
| 9117, speaker: a goodbye that cannot be delivered stops the others | unreached | caught | `room::controller::tests::a_member_whose_speaker_cannot_open_ends_the_room_for_the_others` |
| 9118, speaker: when it cannot open, the user is not told | caught | caught | `media::device_failures::room_output_setup_synchronous_failure_clears_state_and_releases_slot` |
| 9119, speaker: when it cannot open, the room goes on | caught | caught | `media::device_failures::room_output_setup_synchronous_failure_clears_state_and_releases_slot` |
| 9120, join: a session that was replaced while the speaker opened is let in | caught | caught | `room::join_races::roomx_03_a_session_replaced_while_its_speaker_opens_is_not_admitted` |
| 9121, join: Connected is never reported | caught | caught | `room::lifecycle::two_client_room_join_connects_and_reports_join` |
| 9122, join: Connected is reported for every member | missed | caught | `room::controller::tests::a_member_whose_connection_breaks_gives_its_speaker_up_and_can_return` |
| 9123, join: a hang-up before Connected is not looked for | missed | missed | not forced: needs a hang-up from another thread between two polls. The frontend gets one state too many |
| 9124, join: the member is not added to the microphone's connections | caught | caught | `call::accepted_offers::a_member_that_left_a_room_gets_no_more_of_its_audio` |
| 9125, join: the legs are not numbered | caught | caught | `room::join_races::a_member_that_rejoins_on_its_session_is_heard_again` |
| 9126, join: an admission nobody takes forgets the member's earlier connection | caught | caught | `room::controller::tests::an_admission_that_nobody_takes_leaves_the_room_as_it_was` |
| 9127, join: an admission nobody takes stays the member's connection | caught | caught | `room::controller::tests::an_admission_that_nobody_takes_leaves_the_room_as_it_was` |
| 9128, join: an admission nobody takes leaves the connection open | caught | caught | `room::controller::tests::an_admission_that_nobody_takes_leaves_the_room_as_it_was` |
| 9129, join: an admission nobody takes stays in the room | caught | caught | `room::controller::tests::an_admission_that_nobody_takes_leaves_the_room_as_it_was` |
| 9130, join: the leg a newer one replaces stays in the room | missed | caught | `room::controller::tests::a_newer_connection_of_a_member_replaces_the_earlier_one` |
| 9131, join: a member that is back on its connection replaces its own leg | unreached | unreached | not reached: needs a new connection at the memory address of one that broke |
| 9132, join: a hang-up before RoomJoin is not looked for | missed | missed | not forced, as 9123 |
| 9133, join: RoomJoin is not reported | caught | caught | `room::controller::tests::an_admission_that_nobody_takes_leaves_the_room_as_it_was` |
| 9134, leave: one of an earlier connection takes the member out | caught | caught | `room::controller::tests::an_admission_that_nobody_takes_leaves_the_room_as_it_was` |
| 9135, leave: a hang-up before RoomLeave is not looked for | missed | missed | not forced, as 9123 |
| 9136, leave: RoomLeave is not reported | caught | caught | `room::controller::tests::an_admission_that_nobody_takes_leaves_the_room_as_it_was` |
| 9137, leave: the member's connection is not forgotten | missed | caught | `room::controller::tests::a_newer_connection_of_a_member_replaces_the_earlier_one` |
| 9138, leave: the leg keeps its speaker | caught | caught | `call::accepted_offers::a_member_that_left_a_room_gets_no_more_of_its_audio` |
| 9139, room: the signal that ends the call is ignored | missed | missed | equivalent: every hang-up also cancels the token of 9106 |
| 9140, completion: the end of an earlier leg takes out the later one | caught | caught | `room::join_races::a_member_that_rejoins_on_its_session_is_heard_again` |
| 9141, completion: a leg whose connection broke keeps its speaker | missed | caught | `room::controller::tests::a_member_whose_connection_breaks_gives_its_speaker_up_and_can_return` |
| 9142, microphone: the end of its task is ignored | missed | missed | cannot run: the stream error of a microphone that ends is handled first |
| 9143, room: a closed channel ends the room without a word | unreached | unreached | cannot run: the registry holds a sender until this controller has removed the room |
| 9151, join: a cancellation while the microphone is planned is ignored | missed | caught | `room::join::tests::a_join_cancelled_while_the_user_selects_a_microphone_returns_at_once` |
| 9152, join: a failed setup returns before the controller has cleaned up | missed | missed | not forced: the controller cleans up without a further wait, a moment later |
| 9153, join: a cancellation while the controller sets up is ignored | caught | caught | `room::lifecycle::cancelled_room_join_while_queuing_members_resolves_and_tears_down` |
| 9154, join: a cancellation during the setup returns before the slot is free | caught | caught | `room::join_races::a_cancelled_join_returns_once_its_room_has_released_the_slot` |
| 9155, members: a cancellation while they are told is ignored | missed | missed | equivalent: the controller sees the same cancellation, and its end ends the wait |
| 9156, members: a cancellation while they are told does not wait for the room's end | unreached | caught | `room::join::tests::a_join_cancelled_at_any_step_releases_the_slot_and_the_microphone` |
| 9157, members: a hang-up while they are told is ignored | missed | caught | `room::join::tests::a_hang_up_while_the_members_are_told_ends_the_join_with_its_room` |
| 9158, members: a hang-up while they are told returns before the slot is free | unreached | caught | `room::join::tests::a_hang_up_while_the_members_are_told_ends_the_join_with_its_room` |
| 9159, members: they are not told | caught | caught | `session::trace_file::an_unexpected_message_from_a_room_member_is_traced_without_its_content` |
| 9160, registration: a cancellation while a shutdown holds the list is ignored | missed | caught | `room::join::tests::a_join_cancelled_behind_a_shutdown_starts_no_controller` |
| 9171, manager: a shutdown is ignored | caught | caught | `call::lifecycle::cancelled_start_call_before_acquisition_leaves_slot_idle` |
| 9172, manager: a replaced runtime is ignored | caught | caught | `room::join_races::a_room_published_between_two_manager_lifetimes_ends_at_shutdown` |
| 9173, manager: the end of the directory is ignored | missed | caught | `runtime::manager::iteration::tests::an_iteration_whose_directory_fails_ends_and_releases_its_endpoint` |
| 9174, manager: the end of the directory counts as a normal end | unreached | caught | `runtime::manager::iteration::tests::an_iteration_whose_directory_fails_ends_and_releases_its_endpoint` |
| 9175, manager: a worker that panicked is ignored | caught | caught | `runtime::manager_states::a_session_that_panics_restarts_the_manager_and_every_session` |
| 9176, manager: a dial that ended still counts as running | caught | caught | `contact_removal::contact_removal_with_a_dial_in_flight_then_re_add_connects` |
| 9177, manager: a start that waits for the end of a dial is forgotten | caught | caught | `runtime::manager::iteration::tests::a_start_right_after_a_failed_dial_is_dialed_once_the_worker_exits` |
| 9178, manager: the end of a room dial is not passed on | caught | caught | `room::lifecycle::room_reconciles_a_missing_session_without_another_join` |
| 9179, manager: incoming connections are not taken | caught | caught | `call::lifecycle::accept_prompt_cancellation_is_visible_only_after_pending_slot_release` |
| 9180, manager: a room's request to dial waits for the timer | caught | caught | `room::lifecycle::room_peer_disconnect_emits_room_leave_once` |
| 9181, manager: the timer does not dial members again | caught | caught | `call::accepted_offers::the_later_leg_of_a_rejoined_member_is_retired_once_with_its_connection` |
| 9182, manager: queued starts are not taken | caught | caught | `runtime::manager::iteration::tests::a_start_right_after_a_failed_dial_is_dialed_once_the_worker_exits` |
| 9191, call: a cancellation while the microphone is staged is ignored | missed | missed | equivalent here: only the browser build waits for the microphone at this point |
| 9192, call: a cancellation while it waits for a session is ignored | missed | caught | `runtime::manager::iteration::tests::requests_the_user_takes_back_do_not_wait_for_what_holds_them` |
| 9193, call: a session that arrives while it waits is not seen | caught | caught | `call::hang_up_delivery::a_hang_up_right_before_a_restart_stops_the_ringing` |
| 9194, audio test: its end before it has the slot is ignored | missed | caught | `runtime::readiness::an_audio_test_ended_while_the_manager_starts_returns_at_once` |
| 9195, audio test: a manager that is not ready is ignored | caught | caught | `runtime::readiness::fresh_handle_rejects_all_runtime_dependent_starts` |
| 9196, audio test: its end while the microphone is planned is ignored | missed | caught | `runtime::manager::iteration::tests::requests_the_user_takes_back_do_not_wait_for_what_holds_them` |
| 9201, events: an answer of the frontend releases nothing that waits | caught | caught | `frontend_events::tests::a_sleeping_frontend_gets_three_prompts_and_then_the_one_that_still_rings` |
| 9202, events: a delivery whose cause is over is still waited for | caught | caught | `frontend_events::tests::no_state_of_a_room_follows_its_end_and_the_next_room_starts_afresh` |
| 9203, events: a delivery whose cause is over counts as answered | missed | missed | equivalent: no event has both a cause that can end and a caller that waits for the answer |
| 9204, events: a delivery that nobody waits for any more is kept | caught | caught | `room::lifecycle::cancelled_room_join_while_queuing_members_resolves_and_tears_down` |

One effect was seen and left as it is. A room reports `Connected` when the speaker of its first member opens.
If that member's session gives up at this moment, no `RoomJoin` follows, and the room shows as connected with
nobody in it, as it also does after its last member has left.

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
| After MS-ROOMS-24 and 25, at 2f1b2bce with retries off: main suite | 705 of 705, 25 s |
| All integration tests | 411 of 411, 193 s |
| The new integration tests, `--stress-count 10` | 10 of 10 rounds of 6 tests, 109 s |
| Unit tests of the room controller, the room join and the manager iteration, `--stress-count 10` | 10 of 10 rounds of 24 tests, 5 s |
| After MS-ROOMS-29, with retries off: main suite | 786 of 786, 32 s |
| All integration tests | 461 of 461, 210 s |
| All integration tests, `--stress-count 3` | 3 of 3 rounds of 461 tests |
| The tests of the runtime, of restarts and of `session::admission::`, `--stress-count 10`, before the rebase | 10 of 10 rounds of 61 tests, 342 s |
| After MS-ROOMS-30 to 36, at 11de5fb4 with retries off: main suite | 817 of 817, 33 s |
| All integration tests | 464 of 464, 213 s |
| Unit tests of the endpoint and the settings, `--stress-count 10` | 10 of 10 rounds of 48 tests, 53 s |
| Integration tests of the network settings, `--stress-count 10` | 10 of 10 rounds of 9 tests, 308 s |
| `cargo check` for `wasm32-unknown-unknown` and for Android `arm64-v8a`, and the bridge codegen | Both pass, and the bindings do not change |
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
- Battery use and a real mobile network for MS-ROOMS-02. On an Android emulator a member that started 106
  seconds late was reached 11.4 seconds after its start, see [tooling.md](tooling.md#on-an-android-emulator).
- A relay that is reached slowly during a room join, beyond what the frontend gate in MS-ROOMS-01 holds.
