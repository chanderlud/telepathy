# Finding register

Every finding from the area audits and reviews, with its final status. Where a report and this register differ, the register is right, because the reports were written before the checks that corrected them.

| Status | Meaning |
| --- | --- |
| Reproduced | A test at `614213e1` shows the behaviour in the running code |
| Shown with a pause | A test shows it, using an injected delay or an artificial schedule |
| Confirmed by reading | A second model checked the source and agreed |
| Changed | The problem stands and the proposal was corrected |
| Rejected | The finding or its proposal is wrong, for the reason given |
| Fixed | Repaired in the code, see [Progress](README.md#progress) |
| Left | Not changed, for the reason given |

"Built" means that a prototype exists and was tested. "Rec" is the recommendation number in [README.md](README.md).

## Calls

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| CALL-01 | A ringing slot does not know its offer or deadline and can be left behind | Fixed | 3 |
| CALL-02 | Facts about one call are kept in six stores | Fixed | 3 |
| CALL-03 | Eleven places report the end of a call | Fixed. The end is queued under the lock | 3 |
| CALL-04 | `end_call` and call events do not name their call | Fixed. Call events carry the call's ID and `end_call` takes it | 6 |
| CALL-05 | Two waits for a frontend answer serve only tests, and the Flutter lock delays later events | The lock effect is fixed. The two waits stay. They cost a dial or a start one turn of the frontend, and about 20 places in the tests use them as their hold point | 1, 6 |
| CALL-06 | Eight error variants are never built, and lock poisoning makes the slot fallible | Fixed | 3, 7 |
| CALL-07 | Dropping an audio test leaves the slot taken | Fixed. Users could not reach it | 3 |
| CALL-08 | The facade holds call policy and is mirrored for the CLI | The mirror is removed. The start and end of a call stay in the facade, where they join the runtime, the directory and the slot | 6 |
| CALL-09 | The chat size check repeats the wire encoding | Fixed | 7 |
| CALL-10 | Six slot tests repeat one assertion | Fixed | 3 |

## Sessions and negotiation

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| SESS-01 | Nobody reads the answer to a parked prompt | Fixed | 3 |
| SESS-02 | A held call and its slot can change separately | Fixed | 3 |
| SESS-03 | Crossed offers skip the normal checks | Fixed. An old app that drops its own call can still leave the other person alone in one | 2 |
| SESS-04 | Buffered messages can be skipped when a call starts | Fixed. No current app sends the sequence | 5 |
| SESS-05 | Waiting connections are owned by the directory and by a second registry | Installing a waiting connection cannot fail. The registry stays a part of the directory. Merging it would change several lifetimes at once, and no known defect is left in it | 5 |
| SESS-06 | A connection monitor outlives its session | Fixed | 5 |
| SESS-07 | A replacement wait polls every 10 ms | Fixed | 5 |
| SESS-08 | A checked start turns back into an unchecked slot acquisition | Fixed | 3 |
| SESS-09 | A keepalive can end a room member's session | Fixed | 5 |

## Rooms and runtime

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| ROOM-01 | "Is this room live" is worked out in several places | Fixed. One query leaves out a room that is ending | 9 |
| ROOM-02 | Separate cancellation roots, and room tasks are never aborted in Flutter builds | Fixed on native builds. The controller keeps its operation token, because two tests cancel after publication | 9 |
| ROOM-03 | Four copies of the peer retirement sequence | Fixed. An ordinary leave keeps the connection | 9 |
| ROOM-04 | The room's early audio state is unused | Rejected. Every room connection uses it, and removing it failed an existing test | 4 |
| ROOM-05 | Direct dials are tracked in three maps | Fixed. One record per running dial | 9 |
| ROOM-06 | A second copy of the identity, and a revision number that a token already provides | The number is replaced by the token. The identity copy stays, because it protects an old iteration that is still closing | 9 |
| ROOM-07 | The two-step profile switch should be one call | Left, and the proposed replacement is rejected. The two sides can only disagree when the core refuses the switch before its manager has first started, and the app starts it before it shows a screen. After any other failure both are on the new profile and the core keeps trying | None |
| ROOMX-01 | A leave is ignored after a rejoin | Rejected. A test shows that the later leave is honoured | None |
| ROOMX-02 | A failed microphone open returns success from the join | Left. The error arrives once, as `CallEnded` with the ID the join returned. Returning it as well would show it twice | 9 |
| ROOMX-03 | A replaced session can still be admitted to a room | Fixed | 9 |
| ROOMX-04 | Finished controller handles are kept until shutdown | Fixed | 9 |
| ROOMX-05 | Cleanup treats a stuck worker as stopped | Fixed on native builds with ROOM-02. A browser task cannot be aborted. No current worker triggers it | 9 |
| ROOMX-06 | One failed speaker ends the room | Reproduced for the local user only. Intended, as decided by the project owner on 2026-12-25 | None |

## Media and platform

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| MEDIA-01 | Stopping a video share holds up the call's other controls | Fixed. Includes stops that come from the peer | 9 |
| MEDIA-02 | One statistics slot could replace the forwarder of each call | Rejected as written. A test showed an old zero overwriting new values. The version with call numbers saves no lines, so the forwarders stay | 9 |
| MEDIA-03 | The announced and opened audio settings can differ | Fixed | 4 |
| MEDIA-04 | The overlay's state and window thread have no owner | Left. It needs a Windows machine to test the window thread. The fields nothing read are gone | 9 |
| MEDIA-05 | Video events bypass the event dispatcher | Fixed. They keep their own order, and the last ones can arrive after the call's end. The app ignores those | 6 |
| MEDIA-06 | The iOS audio session stays active when setup fails | Fixed. Only CI builds it, and no failed setup was tried on a device | 9 |
| MEDIA-07 | Playback cannot be tested without ffplay | Fixed. A stand-in process takes the place of ffplay | 9 |
| MEDIA-08 | One pending share is kept in a map and stopped twice | Fixed | 7 |
| MEDIAX-01 | An old call can clear the next call's overlay values | Fixed | 9 |
| MEDIAX-02 | A capability refresh blocks readers of the cached value | Fixed | 9 |
| MEDIAX-03 | Live audio queues have no limit | Fixed. Each queue holds one second at its stream's sample rate. A full output device never filled it | 9 |

## Frontend API

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| API-01 | Dart rebuilds the call's state from events without a call ID | Fixed with call IDs. The full snapshot is not needed for any known defect | 6 |
| API-02 | A late answer to the accept prompt is lost | Fixed | 6 |
| API-03 | Awaited callbacks reorder events | Fixed. One handler receives every event. The proposed pull queue is rejected | 6 |
| API-04 | Settings use three mechanisms and two sets of checks | Fixed. Network and codec settings are plain values, and one call applies the network settings. The audio setters stay, because each takes effect at once and cannot fail halfway. The screen share settings stay an object, because FFmpeg has to try them | 6 |
| API-05 | The native facade repeats the handle | Fixed | 6 |
| API-06 | A contact has two IDs, and two screens use the wrong one | The lookups are fixed, and the core names contacts by peer ID only. The stored key stays, because changing it would silently drop one of two saved contacts with the same peer ID | 6 |
| API-07 | Limits are written on both sides | Overstated. The video bitrate, the only limit checked in Dart alone, is now checked in the core too | 6 |
| API-08 | A chat message does not name its call | Fixed. A late message saves its files and stays out of the next conversation | 6 |
| API-09 | Starting a screen share asks twice | Fixed | 6 |
| API-10 | Unused exports | Fixed, except three items that are in use. `_decoders` selects the video decoder, Dart shows `SessionStatus::Unknown` before the first status, and tests build settings with the generated `default_` constructors | 6 |
| REV-05 | A member who reconnects is listed twice and stays after leaving | Fixed | 1 |

## Review of the finished changes

Four models reviewed the finished pull requests on 2026-12-26. These are the findings that led to a change.

| ID | Finding | From | Status |
| --- | --- | --- | --- |
| FIX-01 | A hang-up that is the first thing a peer says on a waiting connection is not applied until that connection takes over. The offer can be answered meanwhile, and a call that already answered it goes on | Before the audit | Fixed. A withdrawal now ends the call it belongs to on any connection |
| FIX-02 | A member who leaves and rejoins a muted room on one connection never hears it again | Before the audit | Fixed |
| FIX-03 | Two overlapping refused saves can leave refused network settings in the core | #182 | Fixed |
| FIX-04 | Stored network settings that cannot be read are replaced by defaults without IPv6 | #182 | Fixed |
| FIX-05 | What the user types while network settings are saved is overwritten | #182 | Fixed. The form is disabled meanwhile |
| FIX-06 | A save that a later restart replaces is reported as offline | #182 | Fixed |
| FIX-07 | A dropped audio test keeps reporting levels and leaves a volume entry behind | Before the audit | Fixed. Users could not reach it |
| FIX-08 | A crossing offer with an oversized ringtone is accepted | Before the audit | Fixed |
| FIX-09 | The live audio queues hold three seconds at 16 kHz | #181 | Fixed, see MEDIAX-03 |
| FIX-10 | A room controller that panics is not logged | #181 | Fixed |
| FIX-11 | The peer hangs up on its crossing offer just before the app answers it, and the user's own call ends too | Before the audit | Fixed. The user's own call goes on |
| FIX-12 | A hang-up is lost when two connections in a row fail before they deliver it, and the other side rings until the offer expires | Before the audit | Fixed. Every new connection repeats it while the other side may ring |
| FIX-13 | A hang-up is lost when the manager restarts or the app quits right after it | Before the audit | Fixed. The restarted manager repeats it |
| FIX-14 | A room member who leaves and rejoins on the same connection can go silent both ways | Before the audit | Fixed. The old output task's end no longer retires the new one |
| FIX-15 | In the browser, a call that loses its connection right after the microphone opened is held with the microphone on, for up to ten seconds | Before the audit | Fixed. A held call closes the microphone |
| FIX-16 | A room the user has just left can still be offered to a member, who sees the user join, leave and join again | Before the audit | Fixed. A hang-up ends the room at once |

## Audio crate

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| AUDIO-01 | A processor thread fails without telling anyone | Fixed without the proposed join, which would hang | 4 |
| AUDIO-02 | Three versions of the ring buffer wait | Fixed for the sound player: its writer waits with a bound, and its output callback wakes it once. The fades stay, and device callbacks keep a read that never blocks | 7 |
| AUDIO-03 | Internal modules are public for tests | Left. The conversions are now five safe functions with defined results, so no caller can misuse them, and the integration tests need the module | 7 |
| AUDIO-04 | The buffer pool costs more than it saves | Fixed with plain `Bytes` | 7 |
| AUDIO-05 | The sound player repeats the output path | Left. The review halved the saving, and merging the Flutter objects first would change the app's API and every fake for no known defect | 7 |
| AUDIO-06 | Sample rates are checked by three rules, and two can disagree | Fixed as part of the capture plan. The limit on a peer's rate stays | 4 |
| AUDIO-07 | Hand-written SIMD saves about 1 µs per frame | Fixed. ARM and Safari were not timed | 7 |
| AUDIO-08 | Items with no caller | Fixed. Partial reads and `SeaResidualSize::from` stay | 7 |
| AUDIO-09 | The audio host has a different shape on the web | Fixed as far as confirmed: the web microphone has a `sample_rate()` accessor | 7 |
| AUDIO-10 | Documentation describes behaviour the crate does not have | Fixed | 7 |
| AUDIOX-01 | A request for no samples ends the microphone | Fixed | 1 |
| AUDIOX-02 | One NaN sample crashes the input thread | Fixed. It also affected the resampler on every platform | 1 |
| AUDIOX-03 | The rate limit for peers rejects some working microphones | Fixed. A microphone at such a rate is announced as 48 kHz and resampled. The limit stays | 4 |

## Tests and CLI

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| TEST-01 | Tests observe private state, log lines and real time | One readiness test uses a paused clock. The other timed tests cross real connections, which a paused clock cannot drive | 8 |
| TEST-02 | The harness is rebuilt in many modules | Fixed. One builder, one gate and one event log, 819 lines fewer | 8 |
| TEST-03 | Networked tests repeat pure policy decisions | Left. The call phases have their own table tests now, and each networked test that remains is the one real test of its mechanism | 8 |
| TEST-04 | Better ownership makes some race tests unnecessary | Two start tests are removed. Their bug can no longer be set up. Four of the six join tests stay | 8 |
| TEST-05 | The same scenario is tested at several levels | Three room tests and four system tests are removed. Each bug was put back and another test caught it. The rest are not duplicates | 8 |
| TEST-06 | The scripted peer keeps a second copy of the protocol | The second scripted protocol is gone. The scripted peer keeps its own copy on purpose, so a change to the wire format fails a test | 8 |
| TEST-07 | The CLI repeats the facade and the command schema | The CLI uses the handle directly. The event forwarder and the command list stay, because the review found that replacing them saves no lines | 6 |
| TEST-08 | Public methods exist only for tests | Left. The four observers are what the integration tests watch for states that have no event, such as a room that must not be published yet | 8 |

## Whole-system findings

The whole-system review numbered its own findings SYS-01 to SYS-07 and REV-01 to REV-10. Most of them join or correct findings above.

| ID | Joins or corrects | ID | Joins or corrects |
| --- | --- | --- | --- |
| SYS-01 | CALL-02, SESS-02 | REV-01 | SESS-03 |
| SYS-02 | CALL-04, API-01 | REV-02 | CALL-01 to CALL-03, SESS-01, SESS-02, SESS-08 |
| SYS-03 | ROOM-01, ROOM-03 | REV-03 | SESS-04, SESS-06, SESS-09 |
| SYS-04 | MEDIA-05 | REV-04 | Rejects ROOM-04 and supports MEDIA-03 |
| SYS-05 | ROOM-05 | REV-05 | Listed under Frontend API |
| SYS-06 | SESS-05 | REV-06 | API-02, API-03, API-08 |
| SYS-07 | TEST-03 | REV-07 | AUDIO-01, AUDIOX-01, AUDIOX-02 |
| | | REV-08 | MEDIA-02, MEDIAX-01 |
| | | REV-09 | TEST-07, CALL-08 |
| | | REV-10 | TEST-04, TEST-05. Its claim that each system test runs eight times is right, because `conftest.py` applies the iterations through an automatic fixture |
