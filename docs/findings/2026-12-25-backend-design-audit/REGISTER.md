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

"Built" means that a prototype exists and was tested. "Rec" is the recommendation number in [README.md](README.md).

## Calls

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| CALL-01 | A ringing slot does not know its offer or deadline and can be left behind | Reproduced. Built | 3 |
| CALL-02 | Facts about one call are kept in six stores | Confirmed by reading. Built | 3 |
| CALL-03 | Eleven places report the end of a call | Confirmed by reading. Built. The end is queued under the lock | 3 |
| CALL-04 | `end_call` and call events do not name their call | Confirmed by reading. Not built | 6 |
| CALL-05 | Two waits for a frontend answer serve only tests, and the Flutter lock delays later events | The lock effect is fixed. The two waits stay until the tests that rely on them have another hold point | 1, 6 |
| CALL-06 | Eight error variants are never built, and lock poisoning makes the slot fallible | Confirmed. Built | 3, 7 |
| CALL-07 | Dropping an audio test leaves the slot taken | Reproduced. Built. Users cannot reach it today | 3 |
| CALL-08 | The facade holds call policy and is mirrored for the CLI | Confirmed by reading. The mirror's removal is built | 6 |
| CALL-09 | The chat size check repeats the wire encoding | Confirmed. Built | 7 |
| CALL-10 | Six slot tests repeat one assertion | Confirmed. Built | 3 |

## Sessions and negotiation

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| SESS-01 | Nobody reads the answer to a parked prompt | Reproduced. Built | 3 |
| SESS-02 | A held call and its slot can change separately | Reproduced in a unit test. The window is about 2 µs. Built | 3 |
| SESS-03 | Crossed offers skip the normal checks | Reproduced with two real clients. Built | 2 |
| SESS-04 | Buffered messages can be skipped when a call starts | Reproduced with a scripted peer. No current app sends the sequence. Built | 5 |
| SESS-05 | Waiting connections are owned by the directory and by a second registry | Confirmed by reading. The first step is built. The rest should wait for the call owner | 5 |
| SESS-06 | A connection monitor outlives its session | Reproduced. Built | 5 |
| SESS-07 | A replacement wait polls every 10 ms | Confirmed by reading. Built | 5 |
| SESS-08 | A checked start turns back into an unchecked slot acquisition | Confirmed by reading. No failure shown. Built | 3 |
| SESS-09 | A keepalive can end a room member's session | Reproduced with real clients. Built | 5 |

## Rooms and runtime

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| ROOM-01 | "Is this room live" is worked out in several places | Changed. Abandoned entries must become retiring. Start with one snapshot query | 9 |
| ROOM-02 | Separate cancellation roots, and room tasks are never aborted in Flutter builds | Changed. The abort fix is built. The controller must keep its operation token, because two tests cancel after publication | 9 |
| ROOM-03 | Four copies of the peer retirement sequence | Changed. An ordinary leave must not close the connection | 9 |
| ROOM-04 | The room's early audio state is unused | Rejected. Every room connection uses it, and removing it failed an existing test | 4 |
| ROOM-05 | Direct dials are tracked in three maps | Changed. Merge the maps first | 9 |
| ROOM-06 | A second copy of the identity, and a revision number that a token already provides | Changed. Compare tokens first. The identity copy protects an old iteration that is still closing | 9 |
| ROOM-07 | The two-step profile switch should be one call | The mismatch after a failed commit is real. The proposed replacement is rejected | None |
| ROOMX-01 | A leave is ignored after a rejoin | Rejected. A test shows that the later leave is honoured | None |
| ROOMX-02 | A failed microphone open returns success from the join | Reproduced. The error still arrives as `CallEnded`. Low value | 9 |
| ROOMX-03 | A replaced session can still be admitted to a room | Shown with a pause. Membership settles when the replacement joins | 9 |
| ROOMX-04 | Finished controller handles are kept until shutdown | Reproduced. 25 handles after 25 rooms. Small effect | 9 |
| ROOMX-05 | Cleanup treats a stuck worker as stopped | Shown with a pause. No current worker triggers it | 9 |
| ROOMX-06 | One failed speaker ends the room | Reproduced for the local user only. Intended, as decided by the project owner on 2026-12-25 | None |

## Media and platform

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| MEDIA-01 | Stopping a video share holds up the call's other controls | Shown with a held worker. Include stops that come from the peer | 9 |
| MEDIA-02 | One statistics slot could replace the forwarder of each call | Rejected as written. A test showed an old zero overwriting new values. A version with call numbers is built and saves no lines | 9 |
| MEDIA-03 | The announced and opened audio settings can differ | Reproduced in a direct call. Shown with a pause in a room. Built | 4 |
| MEDIA-04 | The overlay's state and window thread have no owner | Changed. More work than first estimated. No Windows build | 9 |
| MEDIA-05 | Video events bypass the event dispatcher | Confirmed by reading. Built with the single handler | 6 |
| MEDIA-06 | The iOS audio session stays active when setup fails | Confirmed by reading. No iOS build | 9 |
| MEDIA-07 | Playback cannot be tested without ffplay | Confirmed by reading. Only the command seam is needed | 9 |
| MEDIA-08 | One pending share is kept in a map and stopped twice | Confirmed. Built. Saves two lines | 7 |
| MEDIAX-01 | An old call can clear the next call's overlay values | Shown with a pause. Built | 9 |
| MEDIAX-02 | A capability refresh blocks readers of the cached value | Shown with a pause | 9 |
| MEDIAX-03 | Live audio queues have no limit | Shown with a stalled worker. Rejected for a full output device, which drops frames | 9 |

## Frontend API

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| API-01 | Dart rebuilds the call's state from events without a call ID | Changed. Add IDs first. A full snapshot can wait | 6 |
| API-02 | A late answer to the accept prompt is lost | Reproduced in the real app. Built | 6 |
| API-03 | Awaited callbacks reorder events | The order is fixed. One handler for all events is still open. The proposed pull queue is rejected | 6 |
| API-04 | Settings use three mechanisms and two sets of checks | The failed restart is fixed. Settings that cannot connect are kept and shown as offline, as decided on 2026-12-25. Settings as values are not built | 6 |
| API-05 | The native facade repeats the handle | Confirmed by reading. Built | 6 |
| API-06 | A contact has two IDs, and two screens use the wrong one | The lookups are fixed. Changing the stored key needs a rule for duplicates | 6 |
| API-07 | Limits are written on both sides | Overstated. Only the video bitrate is checked in Dart alone | 6 |
| API-08 | A chat message does not name its call | The reproduced case is fixed with API-03. Call IDs on messages are still open. A late message must still save its files | 6 |
| API-09 | Starting a screen share asks twice | Confirmed by reading | 6 |
| API-10 | Unused exports | Confirmed by reading, except `_decoders`, which selects the video decoder | 6 |
| REV-05 | A member who reconnects is listed twice and stays after leaving | Fixed | 1 |

## Audio crate

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| AUDIO-01 | A processor thread fails without telling anyone | Reproduced. Built without the proposed join, which would hang | 4 |
| AUDIO-02 | Three versions of the ring buffer wait | Changed. Device callbacks need a read that never blocks. Keep the two fades | 7 |
| AUDIO-03 | Internal modules are public for tests | Changed. Hide the conversion code and keep the integration tests | 7 |
| AUDIO-04 | The buffer pool costs more than it saves | Changed. The proposed replacement copied each frame. A corrected version is built | 7 |
| AUDIO-05 | The sound player repeats the output path | Changed. Merge the Flutter objects first | 7 |
| AUDIO-06 | Sample rates are checked by three rules, and two can disagree | Reproduced. Built as part of the capture plan. Keep the limit on a peer's rate | 4 |
| AUDIO-07 | Hand-written SIMD saves about 1 µs per frame | Confirmed by measurement. Built, with defined results for NaN and infinity | 7 |
| AUDIO-08 | Items with no caller | Confirmed. Built. Partial reads and `SeaResidualSize::from` stay | 7 |
| AUDIO-09 | The audio host has a different shape on the web | Overstated. Only the `sample_rate()` accessor is worth adding | 7 |
| AUDIO-10 | Documentation describes behaviour the crate does not have | Confirmed by reading | 7 |
| AUDIOX-01 | A request for no samples ends the microphone | Fixed | 1 |
| AUDIOX-02 | One NaN sample crashes the input thread | Fixed. It also affected the resampler on every platform | 1 |
| AUDIOX-03 | The rate limit for peers rejects some working microphones | Confirmed by reading for 8, 176.4 and 192 kHz | 4 |

## Tests and CLI

| ID | Finding | Status | Rec |
| --- | --- | --- | --- |
| TEST-01 | Tests observe private state, log lines and real time | Changed. 246 of 252 async tests use several threads, so paused time only suits new tests | 8 |
| TEST-02 | The harness is rebuilt in many modules | Confirmed by reading. Partly built | 8 |
| TEST-03 | Networked tests repeat pure policy decisions | Confirmed by reading. Keep one real test for each mechanism | 8 |
| TEST-04 | Better ownership makes some race tests unnecessary | Changed. Four of the six join tests stay | 8 |
| TEST-05 | The same scenario is tested at several levels | Changed. The malformed-command scenario and both chat tests are not duplicates | 8 |
| TEST-06 | The scripted peer keeps a second copy of the protocol | Changed. The literal bytes are in place. Sharing code is still open | 8 |
| TEST-07 | The CLI repeats the facade and the command schema | Changed. Smaller saving than claimed. The output must still drain at shutdown | 6 |
| TEST-08 | Public methods exist only for tests | Confirmed by reading. Narrow them after the call owner lands | 8 |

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
