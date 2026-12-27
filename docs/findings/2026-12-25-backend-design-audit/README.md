---
title: Backend design audit, 2026-12-25
date: 2026-12-25
module: telepathy
tags: [architecture, refactoring, call-slot, negotiation, audio, frb, testing]
problem_type: design-audit
---

# Backend design audit, 2026-12-25

This audit covers the Rust backend, its tests, the CLI, the system-test harness and the Flutter code that uses the backend API. It was made at `614213e1`, the head of #165. No production code changes with it. The designs recommended here were built and tested in throwaway worktrees, and the measurements below come from those builds.

- [REGISTER.md](REGISTER.md) gives every finding its final status.
- [COVERAGE.md](COVERAGE.md) lists every file and who read it.
- [reports/](reports/README.md) holds the area reports, the reviews, the runtime results and the prototype reports.

## Result

The split into owning actors on 2026-12-12 was sound and should stay. The remaining trouble has two sources.

**Facts about one call are kept in several places.** Whether a call is ringing, accepted, held or ended is spread over the call slot, the held-call store, the parked prompts, the outgoing offers and the session, joined by generation numbers. Of the 63 solution notes in `docs/solutions/runtime-errors/`, 28 are about the lifetime of a session, offer, call or something attached to one. Another 12 are about the runtime and rooms.

**Decisions are taken on one side of a wait and acted on after it.** The peer's room is not compared when two offers cross. The microphone is chosen when the call is offered and chosen again when it opens. An answer to a prompt is given to a session that has gone.

Moving each of those decisions to one owner removes code as well as bugs. Two sets of changes were built and tested. The first combines the audio, session and small fixes and has 316 fewer production lines. The second gives the current call one owner and has 922 fewer. Both pass the main, browser, Flutter and system suites. They overlap, so the two figures cannot be added.

## Defects found

All of these have been repaired, see [Progress](#progress). Each was reproduced at `614213e1` by a test. Rates come from forced timing on one machine and say nothing about how often users meet them.

| What a user sees | Evidence | Finding |
| --- | --- | --- |
| Two people call each other at the same moment, one directly and one through a room. One ends up in a room and the other in a direct call, each shown as connected | 96 of 300 rounds between two real clients | SESS-03, fixed |
| Members of two different rooms appear in each other's room | 36 of 300 rounds between two real clients | SESS-03, fixed |
| The microphone or noise suppression is changed while the call rings, and the other side hears the wrong pitch. A 440 Hz tone arrives near 1,310 Hz | 3 of 3 runs. Needs microphones with different sample rates | MEDIA-03, AUDIO-06, fixed |
| A 22.05 kHz microphone with noise suppression on sends 30 ms of sound and then silence. The call stays connected | Two real clients with a mock device | AUDIOX-01, fixed |
| A contact's last chat message appears in the next call, with someone else | 2 of 3 runs of the real app with a burst of attachments | API-03, fixed |
| Accept is pressed just as the offer ends. The app stays on "Connecting" and then declines the next caller without showing a prompt | Real app, with the interface held for 1.0 to 1.8 seconds | API-02, fixed |
| A prompt is accepted while the caller's connection is being replaced and the answer is lost. Pressing End takes five seconds | 5 of 5 runs for each of three cases | SESS-01, fixed |
| After a caller gives up during a connection change, the callee's call slot stays taken with nothing on screen | 3 of 3 runs, still held 10 seconds after the offer's deadline | CALL-01, fixed |
| Two people call each other at the same moment and one hangs up. The other is left in a call that nobody else is in | 200 of 200 rounds between two real clients. Still up after 30 seconds where sampled | SESS-03, fixed |
| The user's own call ends with "Received an unexpected message" because the peer withdrew a different offer | 5 of 5 runs for each of two orders | SESS-03, fixed |
| Network settings that failed to apply and were then discarded stay live and stored | Real app | API-04, fixed |
| A contact with no connection keeps showing as online | 3 of 3 runs with a scripted peer. Should be rare | SESS-06, fixed |
| An unsaved room member appears up to 2.8 seconds late | 27 of 320 joins | SESS-09, fixed |
| A room member who reconnected and then left still shows as online | Flutter controller test, with the event sequence recorded from Rust | REV-05, fixed |
| Room member names show as "Anonymous" for saved contacts | Real app | API-06, fixed |

## Progress

Recommendations 1 to 9 are built, except an owner for the Windows overlay, in the pull requests stacked on the one that adds this audit.

| Change | Notes |
| --- | --- |
| Chat and call events keep their order | [last-chat-message-shown-in-the-next-call](../../solutions/runtime-errors/last-chat-message-shown-in-the-next-call-2026-12-25.md) |
| Microphones at 11.025 and 22.05 kHz keep sending, and a bad sample no longer ends the input thread | [microphone-silent-after-resampler-asks-for-nothing](../../solutions/runtime-errors/microphone-silent-after-resampler-asks-for-nothing-2026-12-25.md) |
| Network settings that cannot connect are kept, and refused ones are undone | [network-settings-that-cannot-connect](../../solutions/ui-bugs/network-settings-that-cannot-connect-2026-12-25.md) |
| Room members have their names and leave the list | [room-members-by-peer-id](../../solutions/ui-bugs/room-members-by-peer-id-2026-12-25.md) |
| Every session message is pinned as bytes | [wire-format-pinned-as-bytes](../../solutions/conventions/wire-format-pinned-as-bytes-2026-12-25.md) |
| A call or room chooses its audio settings once, a failed audio processor ends the call, and microphones at 8, 176.4 and 192 kHz work | [call-audio-settings-read-twice](../../solutions/runtime-errors/call-audio-settings-read-twice-2026-12-25.md) |
| Both sides agree on the call when two offers cross | [crossed-offers-for-different-calls](../../solutions/runtime-errors/crossed-offers-for-different-calls-2026-12-26.md) |
| A keepalive no longer ends a room member's session, and an ended session no longer shows its contact online | [sessions-ended-by-keepalives-and-reported-after-their-end](../../solutions/runtime-errors/sessions-ended-by-keepalives-and-reported-after-their-end-2026-12-26.md) |
| A ringing call ends at its offer's deadline, and one place ends every call | [call-slot-taken-after-the-caller-gave-up](../../solutions/runtime-errors/call-slot-taken-after-the-caller-gave-up-2026-12-26.md) |
| One owner holds every fact about the current call, so an answer or a hang-up is not lost while the caller reconnects | [answer-lost-while-the-caller-reconnects](../../solutions/runtime-errors/answer-lost-while-the-caller-reconnects-2026-12-26.md) |
| Every event arrives through one handler and names its call, so a late Accept shows no call | [accept-pressed-after-the-offer-ended](../../solutions/runtime-errors/accept-pressed-after-the-offer-ended-2026-12-26.md) |
| The audio crate has one version of each sample conversion and no buffer pool, and the integration tests have one client builder, gate and event log | [race-free-test-synchronization-probes](../../solutions/conventions/race-free-test-synchronization-probes-2026-07-28.md) |
| A room admits only a member's current session | [replaced-session-admitted-to-a-room](../../solutions/runtime-errors/replaced-session-admitted-to-a-room-2026-12-26.md) |
| Stopping a share no longer holds up the call | [stopping-a-share-held-up-the-call](../../solutions/runtime-errors/stopping-a-share-held-up-the-call-2026-12-26.md) |
| Everyone in a muted room hears it after the unmute | [room-member-silent-after-rejoining](../../solutions/runtime-errors/room-member-silent-after-rejoining-2026-12-26.md) |
| Network settings are applied whole or not at all | [network-settings-that-cannot-connect](../../solutions/ui-bugs/network-settings-that-cannot-connect-2026-12-25.md) |

The settings fix was larger than estimated. Dart could not tell a refused restart from one that was accepted and could not connect, so the bridge now reports which it was.

## Recommendations in priority order

"Measured" means the change was built and tested. "Estimated" means it was not. Line counts are production lines, with tests and generated code left out.

### 1. Land the small independent fixes

| Fix | Size | State |
| --- | --- | --- |
| Release the Flutter callback lock before waiting for Dart, so a slow file save cannot reorder chat and call events (`flutter.rs:372-379`) | +7 −1 | Built |
| Look room members up by peer ID (`room_widget.dart:323`, `add_entry_dialog.dart:569`). Give the test fakes a contact ID that differs from the peer ID, because today's fakes hide this bug | +10 −2 | Built |
| Keep online room members in a set (`state_controller.dart:311-319`, `room.dart:15`) | +4 −1 | Built |
| Read on when the resampler asks for no samples, also while muted, and bound bad samples before the resampler and the noise suppressor (`processor.rs:110-130`). The second bound can go once the scalar conversions in recommendation 7 land | +35 −8 | Built |
| Keep network settings that save but cannot connect, and show the app as offline. Restore the old settings only when the core refuses the restart (`networking.dart:791-886`) | Rust +63 −20, Dart +116 −47 | Built |

The first sketch of the resampler fix was four lines and would have spun at full speed while the user was muted. Use the measured version.

### 2. Compare what both sides mean when offers cross

**Problem.** `session/negotiation/outgoing.rs:205-254` accepts a crossing offer without comparing its kind or room. The idle loop makes that comparison (`session/idle.rs:287-342`), so the outcome depends on which message was read first.

**Design.** One pure decision takes the kind of call and the room identity of both sides and says whether they mean the same call. Both negotiation paths use it. A `Withdraw` affects only the offer it names.

**Outcome.** Mismatches fell from 96 of 300 and 36 of 300 rounds to none in two runs of the first version. The final version had none in 60 rounds of each kind, and none in the two-build runs below. The change is +413 −140 lines. When the kinds differ, the direct caller hears that the contact is busy and the room continues without them. A session also remembers an offer it dropped to accept the peer's, so a late answer to it is met with a goodbye. That closes the case where one person is left alone in a call.

**Keep.** A replaced session must stay silent towards a direct caller, so the directory still checks the session before Busy is sent.

**Different app versions.** Two real builds, before and after the change, ran 6,400 rounds against each other over a relay.

| Situation | Old with old | New with new | Old with new |
| --- | --- | --- | --- |
| A direct call crosses a room join | Never agree | Always agree | Always agree |
| Joins of two different rooms cross | Never agree | Always agree | Always agree |
| Ordinary call, room join, redial, hang-up while ringing | Always agree | Always agree | Always agree, same timing |
| One person hangs up while both calls cross | Never agree | Always agree | Agree, except when the old app is the one that drops its call, and in 1 of 400 rounds where the hang-up met a call back |

The change can therefore ship without a protocol version. A first version made a new caller wait 12 seconds when an old app ignored the crossing. The final one says "busy" after 20 ms.

### 3. Give the current call one owner

**Problem.** Six stores hold facts about one call.

| Store | Holds |
| --- | --- |
| `CallSlot` (`call/slot.rs:71-96`) | State, peer, generation, last acceptance, last hang-up, last connected |
| `HeldCalls` (`directory/held_call.rs`) | An accepted call whose session was lost |
| Parked prompts (`directory/prompts.rs`) | An open prompt and the slot it belongs to |
| `OutgoingOffers` (`directory/continuity.rs`) | The offer ID and deadline of a dialled call |
| `SessionState` (`session/mod.rs`) | The start permit and the call's port |
| `AudioControls` (`media/controls.rs:37`) | The audio test registration |

Eleven places report the end of a call, and each repeats the rule for when to stay silent.

**Design.** One synchronous owner, locked where `CallSlot` is locked today. A direct call is in one of five phases, and each phase carries only its own data.

| Phase | Data |
| --- | --- |
| Dialing | Our offer and its deadline, and consent to the peer's crossing offer |
| Ringing | The peer's offer, its deadline and the prompt |
| Accepted | The acceptance and the session that answers with it |
| Active | The session that runs the call, and whether the user hung up |
| Held | The acceptance, its expiry and the notice to show if the wait fails |

Ending a call releases it and queues its one event under the same lock. The first design queued the event after unlocking. In a test where the next call connects at once, that put 577 to 2,000 of every 20,000 rounds in the wrong order. Under the lock it was none of 100,000.

**Outcome.** Measured at +1,778 −2,700 lines, 922 fewer. CALL-01, SESS-01, SESS-02 and CALL-07 are closed. An independent review found a microphone regression in the browser and several weaker guards. The regression is fixed, and the review's other findings are fixed or answered in [the prototype report](reports/prototype-calls.md). On the final version the main suite passes 457 of 457, the browser suite 12 of 12, Flutter 581, and the system tests 120 with 3 skipped, as on the base. Two load-sensitive integration tests fail now and then on both versions.

**Land it in two parts.** Steps 1 to 4 bound a ringing call by its offer's deadline, make the slot infallible, release a dropped audio test and end every call in one place. They were tested on their own. Steps 5 to 8 carry the call ID, add the Held phase, move the prompt into Ringing and introduce the phase types. They need a second review.

**Keep.** The session map, candidates, offer history and prompt pause stay in the directory. The call's port stays on the session, whose stop signal closes it. Every change to `call/slot.rs` needs the browser suite, because no other suite runs the microphone code.

### 4. Choose the audio settings once, and report a dead processor

**Problem.** `media/audio.rs` reads the input device and noise suppression when a call is offered and again when the microphone opens. A processor thread that fails only writes a log line (`io/input.rs:491-504`), so the call stays connected and silent.

**Design.** One immutable capture plan per call or room holds the device, suppression model, announced rate and codec settings. The announced header and the opened stream both use it, and every room member's connection uses the room's plan. Each processor thread reports how it ended before it lets go of its channel. A stream that was given up on purpose never counts as a failure.

**Outcome.** The plan is +251 −94 lines and the exit report +242 −94. An independent review approved both. Land the resampler fix first. Without it, the exit report would end calls that are silent today.

**Keep.** Two reviewers thought the room's early audio state was dead code. It is used by every room connection, through a method named for direct calls, and deleting it broke `stale_input_device_returns_room_setup_error_without_call_ended`. The plan replaces it.

### 5. Tighten the session loop

| Change | Outcome | Lines |
| --- | --- | --- |
| The idle loop returns a typed step, so a keepalive cannot end a room member's session | Redials fell from 27 of 320 joins to none | +109 −39 |
| The connection monitor runs inside its session, reports only changes, and queues its status in the directory's turn | Late statuses fell from 194 in 400 restarts to none in 380 | +281 −103 |
| A replacement wait subscribes in the turn that decided to wait, in place of polling every 10 ms | About 50 to 2,200 directory turns per wait become one per change (before: calculated) | +89 −71 |
| Installing a waiting connection cannot fail, so `Admission::KeptExisting` goes | Dead branch removed | +12 −33 |
| One reader hands out buffered and new messages in order | Closes the class by type. No current app triggers it | +89 −56 |

Moving the waiting connections fully into the directory should wait until the call owner has landed. No reproduction asks for it.

### 6. Reduce the frontend API to one ordered event handler

**Problem.** Seven callbacks, a video queue and a statistics forwarder deliver events in separate orders. No call event says which call it belongs to, so Dart rebuilds the call's state from events (`state_controller.dart:15-37`) and guesses. The accept prompt returns its answer through a callback that Rust may have stopped waiting for.

**Target.**

```rust
pub enum CoreEvent {
    Manager(ManagerState),
    Session { peer_id: String, status: SessionStatus },
    Call { call_id: u32, state: CallState },
    IncomingCall(IncomingCall),
    IncomingCallClosed { prompt_id: u32 },
    Chat(ReceivedChat),
    Video(VideoLifecycleEvent),
    Statistics(Statistics),
}

/// False when the offer has already ended. There is no call to show then.
#[frb(sync)]
pub fn answer_call(&self, prompt_id: u32, accept: bool) -> bool;
```

Dart passes one handler. Its returned future stays the acknowledgement that bounds unsaved chat. A synchronous `answer_call` tells Dart in the same step whether there is a call to show.

**Outcome.** Measured in four steps at +1,046 −1,181 lines of Rust and +135 −77 of Dart. A second count that leaves out more test code gives 301 fewer lines of Rust. Both late-Accept tests and both chat tests pass, along with 582 Flutter tests. The step removes the `CoreCallbacks` trait, both callback structs, a generic parameter and `NativeTelepathy`, which only the CLI used.

The version that was built has no prompt registry. The call slot owns the prompt, and the prompt's ID is the call's ID. Call events, chat messages, `start_call`, `join_room` and `end_call` all use that ID.

**Order matters here.** The prototype added prompt IDs through a separate prompt registry and cost +640 −386 lines for that step. Once a ringing call owns its prompt (recommendation 3), `answer_call` can act on that phase and the registry is not needed. Do this after the call owner.

**What this simplifies in Flutter.** Dart follows the core's call ID in place of its own attempt counter. The guard in `unseen_call.dart` stays as a last resort against an open microphone, and now ends only the call it was told about. Network and codec settings are plain values, and one `apply_network_settings` call distinguishes refused from saved but offline. The configuration fakes in the tests are gone.

**Rejected alternatives.** A queue that Dart pulls from would drop call events during its own migration and weaken the limit on unsaved files. A `StreamSink` gives Rust no acknowledgement at all.

### 7. Remove weight that earns nothing

| Change | Lines | State |
| --- | --- | --- |
| Replace 11 hand-written SIMD kernels with one scalar version. A frame costs 0.6 µs more on x86 out of 10,000 µs, and the web build gets faster | +59 −603 | Measured. ARM and Safari not timed |
| Send plain `Bytes` in place of the audio buffer pool, which recycled 8 of 1,000 packets | +59 −445 | Measured |
| Remove audio crate items with no caller | +46 −342 | Measured |
| Remove eight error variants that are never built, and the slot's poisoned-lock errors | +181 −366 | Measured. Included in recommendation 3 |
| Calculate the chat frame size directly (`call/chat.rs:64-136`) | +11 −72 | Measured |
| Remove `NativeTelepathy` and let the CLI use the handle | +69 −279 | Measured. Included in recommendation 6 |

### 8. Make the tests faster to trust

1. **Pin the wire format with literal bytes first.** Built. Every codec test encoded and decoded with the same code, so a changed field order passed. Only the hand-written scripted peer would have noticed.
2. **Test decisions as tables.** The crossing rule and the call phases are now pure or synchronous and need no network. Keep one real test for each mechanism.
3. **Use one client builder, one gate and one event log** in the integration tests.
4. **Delete a test only after its bug has been put back** and another test has caught it. Several tests that looked redundant assert different things.

**Measured.** The byte samples add 311 lines and caught a deliberately swapped field. The shared client builder saves 52 lines and the shared gate and event log 236. The first estimates were several times higher, so do this for consistency and expect little reduction. Three duplicate room tests can go, 281 lines, and each bug that was put back is caught by another test. None of the three reached the code that replaces a duplicate connection, so that branch still needs a test. The gate and event log need a second look before merging, because one of their stress runs failed on a busy machine.

About 132 seconds of the suite is spent waiting for fixed deadlines. Converting one readiness test to a paused clock cut it from 30 seconds to 14 ms. Making the other deadlines adjustable was started and not finished.

### 9. Rooms, media and platform code

These are worth doing and less urgent. None was prototyped unless noted.

| Change | Finding | Note |
| --- | --- | --- |
| Give "is this room live" one definition, with an explicit retiring phase | ROOM-01 | Start with one filtered snapshot in place of seven separate queries |
| One owner for a room's peer connections, with one retirement path | ROOM-03 | An ordinary leave must keep the connection open for a rejoin |
| Let native Flutter builds abort a stuck room task (`room/mod.rs:78-84`) | ROOM-02 | Measured, +14 −16. No current worker was found that needs it |
| One record per running direct dial in place of three maps | ROOM-05 | Makes the policy testable without an endpoint |
| Stop a video share without holding up hang-up and chat | MEDIA-01 | Shown with a held worker. Real FFmpeg was not timed |
| Take a call's statistics turn before its task starts, and let it own the overlay values | MEDIAX-01 | Measured, +86 −45. Shown with an injected pause |
| Release the iOS audio session when setup fails | MEDIA-06 | From reading. No iOS build was made |
| Read cached video capabilities without waiting for a refresh | MEDIAX-02 | Shown with an injected pause |
| Give the Windows overlay an owner that joins its window thread | MEDIA-04 | From reading. No Windows build was made |

## Order of work

The audio, session and small changes were combined into one tree to check that they work together. They conflicted in a handful of files, and the resolutions are recorded in [the combined report](reports/prototype-combined.md). That tree passes 489 main tests, five stress iterations of 298 integration tests, 120 system tests, 12 browser tests and 581 Flutter tests. With six long probes added, one existing test that races by a millisecond failed once in three iterations. The call owner overlaps most of it and was tested on its own, so it goes in afterwards and has to be rebased.

Integration tests failed in bursts, on the base as well, while other builds and system tests ran on the same machine. The cause was not isolated. Run the suites one at a time when comparing versions.

| Step | Work | Depends on |
| --- | --- | --- |
| 1 | Small fixes and wire-format samples. Built | Nothing |
| 2 | Audio capture plan and exit report, after the resampler fix. Built | Step 1 |
| 3 | Crossed offers, then the session loop. Built | Wire samples |
| 4 | Call owner, steps 1 to 4. Built | Nothing. Rebase over step 3 |
| 5 | Call owner, steps 5 to 8. Built | Steps 3 and 4 |
| 6 | Prompt IDs, call IDs, one event handler, CLI on the handle. Built | Step 5 |
| 7 | Removals in the audio crate, chat size, shared test harness. Built | Any time after step 2 |
| 8 | Rooms, media, platform and settings values. Built, except the Windows overlay | Steps 2 and 6 where they touch |

The work can stop after any step and leave the code better than it was. Within step 5, stop only at its end.

## Decisions made

The project owner settled these on 2026-12-25.

1. **A direct call that crosses a room join.** The direct caller hears at once that the contact is busy, and the room continues. The prototype does this.
2. **A failed speaker in a room.** When a user's own output device fails to open, that user leaves the room and the others stay. This is today's behaviour, so nothing changes.
3. **Network settings that save but cannot connect.** They are kept, and the app shows that it is offline.

## Proposals to leave alone

| Proposal | Why |
| --- | --- |
| Delete the room's early audio state | It is in use. See recommendation 4 |
| Replace the two-step profile switch with one call and undo it in Dart | After the core has switched, undoing only the Dart side makes the two disagree |
| Join the audio threads when a handle is dropped | It hangs with every mock device and with two field orders in the core |
| Accept any non-zero sample rate from a peer | The peer could choose the size of the receiver's resampler |
| Share one statistics slot between calls without a call number | An old call's zero overwrites the new call's values, shown by a test |
| Merge everything into one actor, or one enum for every peer state | Calls, sessions and rooms have different lifetimes on purpose |
| Drop held calls, prompt transfer or the control writer | Each protects a recorded bug |
| Collapse the video envelope, roles or sources | Two people can share at once, and old and new versions must coexist |
| Move the shared wire types into a new crate | A public module is enough, after the byte samples exist |

## How the audit was done

Seven area audits read every assigned file in full. A different model then reviewed each report against the source and tried to break its proposals. Two further passes ran the claims as tests. One reviewer formed a view of the whole system before reading any report. The largest designs were then built, and two of those builds were reviewed as if they were pull requests.

The lead auditor assigned the work as follows and wrote these documents.

| Model | Work |
| --- | --- |
| Opus 5.6 | Calls audit, API review, session and room runtime tests, call-owner and audio prototypes |
| Astra 6.3 | Sessions audit, room and media reviews, whole-system review, reviews of the call and audio prototypes |
| GLM 5.4 | Rooms and audio audits, calls and tests reviews, frontend event prototype, final fact check |
| Kimi K3.1 Pro | Media and tests audits, prototypes of the small removals and the test harness |
| Fable 5.2 | Frontend API audit, audio review, session prototype |

The checking changed the result. One finding was refuted by a test (ROOMX-01). One proposal that two reviewers had approved broke an existing test (ROOM-04). Three audio proposals would have caused harm as written. The first size estimate for prompt IDs was about ten times too small.

## Limits

- Nothing was built or run on Windows, macOS, iOS or Android. Findings there come from reading.
- Audio was tested with mock devices. No ARM device or Safari was timed.
- The prototypes are local commits on branches named `codex/backend-audit-*`. They are evidence for these recommendations. Only the call and audio prototypes were reviewed as pull requests would be.
- An old app that drops its own call without telling anyone can still leave the other person alone in a call. Only updating that app fixes it.
- The call owner and the combined tree were tested separately and never together.
- OpenAI's safety filter stopped Astra while it was writing the session reproduction tests. Opus wrote them.
- Generated bridge code was read only where callers needed it.
