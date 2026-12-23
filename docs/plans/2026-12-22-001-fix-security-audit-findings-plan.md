---
title: "fix: Resolve the 2026-12-19 security audit findings"
type: fix
status: implemented
date: 2026-12-22
---

# Resolve the 2026-12-19 security audit findings

The [audit](../findings/2026-12-19-security-audit/README.md) leaves 49 confirmed findings
open on `master` @ `21d7caa0`, plus five that needed validation. This plan reviews each
finding and its test, groups them by root cause, and fixes them in eleven phases of one
pull request each.

46 of the 49 lead to a change, though several are smaller than recorded. Three are closed
without one (SEC-039, SEC-047, SEC-056). The five open leads have enough evidence in source to
act on and are folded into phases. What each still needs is listed under
[Not yet confirmed](#not-yet-confirmed). The repository is public, so read [Landing order](#landing-order)
before pushing anything from this branch.

## What the review changed

Four of these points come from prototypes run against the integration suite. The rest come
from reading the source.

1. **The audit's consent fix breaks real calls.** It clears the accepted answer when the
   call activates and drops the expiry waiver. Applied as written, four collision tests
   that pass today fail, because a caller legitimately re-drives an offer whose call is
   already active on a session that is being replaced.
2. **The hidden call in SEC-001 also happens without an attacker.** In an ordinary dial
   collision the callee's frontend receives
   `[Connected, CallEnded("The session was stopped"), Connected]`. `CallEnded` returns
   Dart to idle and `lib/main.dart:179` drops the second `Connected`, which leaves a live
   microphone with no call on screen.
3. **SEC-041 is also a deadlock between honest peers.** When both sides send a 6 MiB
   attachment at once, each controller waits for the other to read. Neither attachment
   arrives within ten seconds, and `end_call` returns after five seconds with the slot still `ActiveDirect`.
   At 1 MiB both arrive. A write timeout alone would turn the hang into a failed call.
4. **64 KiB is a safe chat text limit.** It lays out in at most 81 ms in the debug test
   engine for the three text shapes measured. 1 MiB takes 22.7 s, so the cost is far from
   linear. No "show more" control is needed.
5. **SEC-011 and SEC-012 stay open if only the sample rate is bounded.** A WAV header at
   8,009 Hz with 480 channels selects the same 92 MB buffer as the reported 1 Hz header.
6. **SEC-005 is worse than recorded.** An empty attachment costs 8 bytes plus its name, so
   one 8 MiB frame can carry several hundred thousand files, and the backlog bound counts
   it as one message.
7. **SEC-053 needs no race.** Every outgoing web call that is declined, busy, unanswered or
   cancelled while ringing leaves the microphone open.
8. **The SEC-049 fix can lose messages.** Cancelling deliveries whenever the call's backlog
   drops can discard a chat that arrives together with the goodbye.
9. **SEC-039 has no effect on the deployed hosts** in browsers that use Chromium's preload
   list, which forces HTTPS for all of `.nexus` and `.dev`. The audit searched only for the project's own names.
10. **SEC-017 can be fixed now for production.** All four n0 production relays negotiate
    `iroh-relay-v3` (checked 2026-12-22). The system-test relay is v1.0.2 and has to be
    upgraded first, or every system and browser test stops starting.

## Review of the findings

All audit tests were run once without retries on `2c7e189d` with Rust 1.99.1, which now
compiles the integration crate. The audit's instruction to use `+stable` is out of date.

| Suite | Result |
|---|---|
| Core integration | 18 fail, 2 pass (controls) |
| Core unit | 2 fail |
| Audio | 4 fail, 1 pass (control) |
| CLI | 1 fails |
| Dart | 36 fail, 8 pass |
| Python | 4 tests fail (SEC-014, SEC-015, SEC-034, SEC-044). SEC-014 was run separately |

"Test" says whether the audit's test, unchanged, describes the right contract after the fix
this plan recommends. Corrections are listed under each phase.

| ID | Assessment | Severity (audit → review) | Test | Phase |
|---|---|---|---|---|
| SEC-001 | Legitimate, wider than recorded | High → High | Keep | 1 |
| SEC-002 | Hardening. Plugin versions are exact and the APK is debug-signed | Medium → None | Delete | 10 |
| SEC-003 | The committed lockfile is honoured unless a manifest drifts | Medium → Low | Delete | 10 |
| SEC-004 | Legitimate | Medium → Medium | Keep | 5 |
| SEC-005 | Legitimate, understated | Medium → Medium | Change | 3, 5 |
| SEC-006 | Legitimate | Medium → Medium | Rewrite | 3 |
| SEC-007 | Legitimate for third-party actions in privileged jobs | Medium → Medium | Change | 10 |
| SEC-008 | Legitimate in part | Medium → Low | Delete | 10 |
| SEC-009 | Legitimate, small once payloads are redacted | Medium → Low | Extend | 3 |
| SEC-010 | Legitimate, needs tag push rights | Medium → Low | Extend | 10 |
| SEC-011, SEC-012 | One defect | Medium → Medium | Replace 011, extend 012 | 7 |
| SEC-013 | Same defect as SEC-001 | Medium → High | Keep | 1 |
| SEC-014 | Hardening | Medium → None | Keep | 11 |
| SEC-015 | Legitimate, and it also reaches the release web job | Medium → Medium | Extend | 11 |
| SEC-016 | Legitimate. Only the sender's own audio is lost | Medium → Low | Keep | 7 |
| SEC-017 | Legitimate | Medium → Low | Add a control | 11 |
| SEC-018, SEC-031 | One defect at seven sites, two of them tested | Medium, Low → Medium | Keep | 3 |
| SEC-019 | Legitimate | Medium → Low | Keep | 3 |
| SEC-020 | Legitimate | Low → Low | Delete | 10 |
| SEC-021 | Hardening. The message list retains the same names | Low → None | Replace | 5 |
| SEC-022, SEC-023, SEC-024 | Hardening, plus a functional bug | Low → None | Keep, change 023's control | 6 |
| SEC-025 | Hardening | Low → None | Keep, run it in CI | 5 |
| SEC-026, SEC-028 | One defect | Low → Low | Change to one limit | 3, 6 |
| SEC-027 | Hardening | Low → None | Keep | 6 |
| SEC-029 | Hardening. The one caller passes equal lengths | Low → None | Extend | 7 |
| SEC-030 | Hardening, plus a functional bug on mobile | Low → None | Extend | 8 |
| SEC-032 | Legitimate | Low → Low | Rewrite | 4 |
| SEC-033 | Legitimate | Low → Low | Keep | 1 |
| SEC-034, SEC-044, SEC-052 | One defect, predictable `/tmp` paths | Low, Medium, open → Low | Merge | 11 |
| SEC-035 | Hardening | Low → None | Replace | 6 |
| SEC-036 | The sanitizer gap is confirmed, the Windows effect is not | Open → Low | Keep | 5 |
| SEC-037 | Fixed by `7006f476` | | | |
| SEC-038 | Hardening. Turning off the DHT is in scope and wildcard ingress stays deferred | Open → None | None | 11 |
| SEC-039 | Not legitimate for the deployed hosts | Medium → None | Delete | Closed |
| SEC-040 | Rejected by the audit, which left two tests failing on purpose | | Delete | Closed |
| SEC-041 | Legitimate, wider than recorded | Medium → High | Keep | 2 |
| SEC-042 | Overstated | Medium → Low | Change | 3, 5 |
| SEC-043 | Same root cause as SEC-001 | Medium → Medium | Change | 1 |
| SEC-045 | Hardening of the system-test CLI | Medium → None | Keep | 4 |
| SEC-046 | Legitimate | Low → Low | Fix the widget test | 5 |
| SEC-047 | Accepted risk. The response has no byte bound, but it comes from one trusted host within 10 s | Low → None | Delete | Closed |
| SEC-048 | Legitimate, no peer trigger known | Low → Low | Keep | 4 |
| SEC-049 | Hardening | Low → None | Keep, add a guard | 4 |
| SEC-050 | Legitimate | Low → Low | Rewrite | 4 |
| SEC-051 | Legitimate | Low → Low | Change | 5 |
| SEC-053, SEC-054 | Legitimate, 053 understated | Open → Low, fix early | Write | 9 |
| SEC-055 | Legitimate | Low → Low | Delete | 6 |
| SEC-056 | Not a vulnerability. The source, lockfile and CI home paths are public | Low → None | Delete | Closed |

## Root causes

| Root cause | Findings | What removes the class |
|---|---|---|
| Consent is stored apart from the offer it answers | 001, 013, 043, 033 | One record per offer that owns its state |
| Tasks that own a call wait for the peer to read | 041 | A writer task per session |
| Any message that fits a frame is accepted, printed and kept | 005, 006, 009, 018, 019, 028, 031, 042 | Limits at the core boundary, redacting `Debug`, bounded log stores |
| The frontend decides who is admitted, and one failure stops it | 032, 045, 048, 049, 050 | Admission from the runtime revision, one guarded callback path |
| A received attachment is identified by a name the peer chose | 004, 021, 025, 036, 042, 046, 051 | Records that belong to their message, one name function |
| The composer limit is unrelated to what can be sent | 022, 023, 024 | One budget and one read path |
| Audio headers are checked separately by each consumer | 011, 012, 016 | A validated `AudioFormat` type |
| Shared directories are used as storage | 030, 034, 044, 052 | Application storage and per-user paths |
| Browser resources have no owner between opening and use | 053, 054 | Ownership by the call slot, cleanup on drop |
| Builds select third-party code by a movable name | 003, 007, 008, 014, 015, 020 | Enforced lockfiles and exact pins |

## Landing order

- **Keep the audit branch local.** `SECURITY.md` says details stay private until patches
  land, and the repository is public. Pushing this branch publishes 49 findings with
  reproductions. This plan is part of the branch.
- **Branch each phase from `master`** and bring over only its own tests, corrected as
  described, with the fix. Do not land a failing test ahead of its fix.
- **Build all eleven phases locally first**, each on its own branch stacked on the one below.
  Nothing is pushed until the whole stack is built and reviewed.
- **Publish one PR stack, with the findings at the top.** The finding records, this plan and
  the `docs/solutions/` entries go in the last PR. The folder is 302 files and 6.9 MB. Leave
  out `agents/` and `coverage-ledger.json`, which only the audit tooling reads.
- **Run CI at the tip only.** Every PR below it carries a `skip ci` label. The label is read
  by the job selector that pull request #147 adds, so that one merges first. The selector
  compares a PR with its base branch, so an unlabelled PR whose base is not `master` must
  compare with `master` instead. Otherwise the tip would test only its own diff.

| Phase | Depends on | Why |
|---|---|---|
| 1 Consent | | |
| 2 Control writes | 1 | Both edit `incoming.rs`, `idle.rs` and the call controller |
| 3 Peer content limits | 2 | Both edit the controller's receive arm |
| 4 Admission and frontend delivery | 1, 2 | All edit session bootstrap and `main.dart` |
| 5 Received attachments | 3 | Relies on the attachment count limit |
| 6 Local input and update check | 3, 5 | Shares the room limit and `chat_controller.dart` |
| 7 Audio input | | |
| 8 Ringtone storage | 7 | Its setter relies on the header check |
| 9 Web microphone | 1 | Both edit call negotiation and the slot |
| 10 Build and release | | |
| 11 Test tooling and relay | | |

Phases 1, 7, 10 and 11 can start in parallel.

## Plan

### Phase 1: an offer owns its answer

Resolves SEC-001, SEC-013, SEC-043, SEC-033 and the hidden call.

**Problem.** `AcceptedAnswerRegistry` (`directory/prompts.rs:69`) and `IncomingOffers`
(`directory/continuity.rs:153`) both describe a peer's offer and can disagree. An answer
survives the end of its call, is renewed each time it is applied (`incoming.rs:364`),
survives a withdrawal, and outlives the eviction of the record that says the offer was
withdrawn.

**Invariant.** The core holds an acceptance only while the frontend shows that call as live.

**Change.**

1. Move the acceptance into `IncomingOfferRecord` as one state (`Open`, `Accepted` or
   `Withdrawn`) and delete `AcceptedAnswerRegistry`. A withdrawal then replaces the
   acceptance, and evicting a record forgets the acceptance with it, so eviction can only
   lead to a fresh prompt. The expiry waiver at `idle.rs:280` becomes part of the state,
   because a deadline applies only to an open offer.
2. Return the offer to `Open` when its negotiation ends, on every path out of
   `negotiate_incoming_call`. The exception is a lost session, meaning the peer's goodbye
   carried `SessionStopped` or `SessionReplaced`, the transport failed, or this session was
   replaced. A replay then has the original deadline and prompts again.
3. Apply a kept acceptance only on a different session from the one that last used it, and
   do not renew its time.
4. When a session is lost within ten seconds of the acceptance, move the call slot to a new
   `AwaitingRedrive` state for up to 2 s, the value of `SUPERSEDED_CALL_RELEASE_TIMEOUT`. Later
   losses end the call at once, because no re-drive can still arrive. Holding the slot is what
   gives the wait an owner. Other callers get `Busy` and a local start is refused. The wait
   runs off the session task, since a deferred candidate that carries the re-drive is promoted
   only after the old session finishes.
5. Resolve that state exactly once.

   | What happens | Result |
   |---|---|
   | The same offer arrives on another session | The call continues and the frontend sees nothing |
   | `end_call` | The acceptance is revoked and the slot released, with no event, as for any local hang-up |
   | The bound passes, the caller withdraws, the contact is removed, or the directory drains | The acceptance is revoked, the slot released and `CallEnded` emitted, before any new prompt |

   An offer accepted before `Connected` follows the same table, because the frontend shows
   "Connecting" by then.
6. Limit prompts per peer in the same per-peer entry, for direct offers only. After a prompt
   ends without an acceptance (declined, expired or withdrawn), answer further offers with
   `Reject{Declined}` for 2 s, doubling to 60 s. Reset on an acceptance or a local call to
   that peer. Room offers share the `Hello` arm and must skip this check. Share the backoff
   formula in `runtime/retry.rs` and `runtime/room_dials.rs`.
7. In `main.dart`, a `Connected` with no live call logs an error and ends the call.

Use separate commits for the offer record (steps 1 to 3), the held state (4, 5 and 7) and the
prompt limit (6).

**Traps.** Neither obvious condition for retiring an acceptance works. "The call activated"
breaks four existing tests. "This session was not replaced" breaks two, because the
caller's goodbye can arrive before the replacement session is admitted. A prototype of
steps 2 and 3 passes all existing integration tests and every replay test except one
assertion in SEC-043, covered next. Pinning withdrawn records against eviction, as the audit
suggests, would let a peer grow the registry without bound.

**Tests.** Keep the SEC-001, SEC-013 and SEC-033 tests. In the SEC-043 eviction test, accept
either a discard or a fresh prompt for the evicted offer, and keep the assertions that it is
never answered, transferred or made active. Merge the three hand-written callers into
`scripted_peer.rs`.

| # | Test | Kind |
|---|---|---|
| S1 | In a dial collision, the callee's frontend never sees `CallEnded` between two `Connected` for one accepted call | Fails first |
| S2 | One test per row of the `AwaitingRedrive` table, each checking the events, the slot and that a later replay prompts | New code |
| S3 | A peer that disappears long after the acceptance ends the call at once | Guard |
| S4 | A replay after call setup failed prompts again | Fails first |
| S5 | A replay on the same session after `Goodbye{SessionReplaced}` is never answered without a new prompt | Fails first |
| S6 | `Hello` and `Withdraw` repeated at wire speed open one prompt per window, an offer after the window rings, and room offers are unaffected | Fails first |
| S7 | The existing re-drive tests in `call/lifecycle.rs` and `call/negotiation_races.rs` | Guard |
| S8 | Unit tests for every state transition, including eviction and expiry | New code |

### Phase 2: no resource owner waits for the peer to read

Resolves SEC-041 and the crossing-attachment deadlock. This is the peer-facing counterpart
of phase 1 in the [network race plan](2026-12-18-002-fix-network-race-audit-findings-plan.md),
which stopped resource owners from waiting for the frontend.

**Problem.** `write_message` waits for stream credit with no bound at 40 call sites. In the
call controller it runs inside a `select!` arm, so the controller reads nothing and sees no
hang-up until the write finishes.

**Change.**

1. Add `ControlWriter`, created in `SessionTransport::new`. It owns the `FramedWrite` on its
   own task, and callers enqueue frames. Dropping it stops the task, so a replaced session does
   not keep its connection and queued bytes alive.
2. Hand the writer one chat at a time and take the next when it has drained. A hang-up then
   still drops queued chat, as it does today.
3. Report when a frame has been written. The caller's offer deadline starts after its `Hello`
   is written (`outgoing.rs:378`), and a `Hello` with a 4 MiB ringtone can sit behind an 8 MiB
   chat.
4. Bound the waiting bytes at one chat plus one `Hello`. A peer that passes the bound by
   triggering replies it does not read ends the session with a transport error.
5. Fail the session when queued bytes make no progress for 30 s. Measure progress, because
   an 8 MiB frame on a slow link can legitimately take longer than any fixed timeout.
6. Flush once, with a bound, when a session exits. Closing a connection discards unread
   stream data, and six places write a last message just before the close. This replaces the
   separate finish in `send_session_stopped_goodbye`.

A prototype turns the SEC-041 test green, delivers crossing 6 MiB attachments in under
0.2 s, and passes every other existing integration test except the one below. Its writes
outside the call controller still waited up to 1 s for the writer to drain. Enqueueing alone
at the other sites, with steps 3 and 6, is untested, so prototype it first.

**Tests.** Keep the SEC-041 test. Rewrite
`race_protocol_transport_chat_queued_at_hang_up_is_not_flushed_into_the_next_call`, whose
setup needs a blocked controller. Its contract stays the same.

| # | Test | Kind |
|---|---|---|
| S9 | Two peers send each other a 6 MiB attachment at once and both arrive | Fails first |
| S10 | A peer that stops reading in the idle loop, a negotiation, a room handshake or a deferred candidate cannot delay `shutdown()` | Fails first |
| S11 | A slow reader that keeps making progress past 30 s receives the whole frame. Unit test with paused time, with the writer generic over its sink | New code |
| S12 | The peer reads the last message written before shutdown, a rejection and a replacement | Guard |

### Phase 3: bound and redact peer content once

Resolves SEC-006, SEC-009, SEC-018, SEC-019, SEC-028, SEC-031, the core half of SEC-026, the
log half of SEC-042 and the per-message half of SEC-005.

**Change.**

1. Add one check beside `chat_message_fits_frame` (`call/chat.rs:119`) for text of 64 KiB,
   50 attachments, and names of 1 KiB. Use it in `send_chat` and in the controller's chat
   arm. On receipt, log the sizes, drop the message and keep the call.
2. Replace the derived `Debug` on `ProtocolMessage`, `Attachment` and `VideoEnvelope` with
   one that prints the variant, scalar fields and payload lengths. All seven logging sites
   become safe without being edited, including `room_handshake.rs:135`, which any room
   member can reach repeatedly. Match exhaustively so a new variant needs a decision.
3. Bound the log stores. `Console.push` keeps 1,000 entries of 4 KiB and `log_frontend`
   truncates at 16 KiB. Trace files move to their own directory, where the appender keeps
   seven of them, and a small writer around it stops each day's file at 64 MiB.
4. Reject rooms of more than 256 members in `RoomJoins::join`, before parsing.
5. In `clear_attachments`, assign `Vec::new()`.

**Traps.** Keep the chat check out of `read_message`, where an error ends the session. Do
not end a session on an unexpected message, because a chat that crosses a hang-up
legitimately reaches the idle loop. The appender prunes by file name prefix, so it
needs a directory of its own. Update `docs/TRACING.md` with the new location.

**Compatibility.** The wire format does not change. An older client that sends a message over
the limits sees it as sent while the new receiver drops it.

**Tests.** Rewrite the SEC-006 Rust test, which needs `send_chat` to accept the oversized
text. Check that `send_chat` refuses it, then send the raw frame from a scripted peer and
check that only the next normal message arrives. Delete the SEC-006 Dart test, which bypasses
the core. In the SEC-028 test, check the specific error and that the call slot is free.

| # | Test | Kind |
|---|---|---|
| S13 | 51 attachments, and a name over 1 KiB, are dropped and the call continues | Fails first |
| S14 | A chat exactly at each limit, with multi-byte text, is delivered | Guard |
| S15 | `Debug` output for every variant omits its payload and stays under a fixed length | Fails first |
| S16 | An unexpected message from a room member is redacted in the trace file | Fails first |
| S17 | Old trace files are pruned, one day's file stops at its limit, and unrelated files are kept | Fails first |
| S18 | Oversized console and frontend log entries are truncated on a character boundary | Fails first |
| S19 | A room of 256 members joins | Guard |

### Phase 4: the core decides admission, and a failing frontend cannot stop it

Resolves SEC-050, SEC-032, SEC-048, SEC-049 and SEC-045.

**Problem.** Every incoming connection asks the frontend who the peer is, twice. The answer
can belong to another profile, can take forever, and is serialized behind a mutex. The
runtime revision already holds its own contact list (`RuntimeSnapshot::contacts`).

**Change.**

1. Add `RuntimeIntent::admit_peer`, which returns the contact and its `PeerScope` from the
   current revision under one lock. Use it at `connect.rs:54` and `bootstrap.rs:65`.
2. Delete the `get_contact` callback and `get_contacts`, which the core never calls, from
   the trait, both frontends and the CLI stalls.
3. Pass the contacts with the identity in `set_identity`, as `prepare_identity_switch`
   already does. The manager dials every desired contact at start, so the `startSession`
   loop in `main.dart` can go. Add `update_contact`, which always succeeds, admits the contact
   without dialing it, and updates the name a live session uses. Call it when a contact is
   added, renamed or changed, before any `start_session`, which can fail. The CLI's
   `add_contact` and `remove_contact` call the core too.
4. Accept at most 64 connections that have not finished the handshake, each with a 5 s
   deadline, and leave the rest waiting in the transport. Refusing them would let a stranger
   with 64 stalled handshakes turn contacts away, and a refused dialer gives up after a few
   attempts.
5. Route every callback without a return value through `notify` in `flutter.rs` and catch
   panics there. This also covers the video and statistics forwarders. Web builds abort on
   panic, so this guard is native only. Check whether the bridge's fallible callback form
   removes the panic on both targets, and record web as open if it does not.
6. For SEC-049, pass the backlog's `overflowed` token as the delivery's cancellation.
   Messages are abandoned only when the call ends because the frontend stopped answering.
7. For SEC-045, hold one permit per chat in the CLI until its line is written, so waiting
   chat stays charged to the core's backlog.

**Compare before replacing.** Measure both designs on the same harness and record the numbers
here. Keep the callback, with the smaller fix of making accepts wait on
`identity_session_gate`, if the core design does not win on every row.

| Measure | Callback today | Core admission must |
|---|---|---|
| Frontend calls per incoming connection | Two, serialized behind one mutex | Make none |
| Time to admit with 1, 100 and 1,000 contacts | Measure | Be no slower at any size |
| Time to admit 50 simultaneous connections | Measure | Be no slower |
| Time to admit while the frontend is busy | Unbounded | Not depend on the frontend |
| Contact lists that decide who may connect | Two, the frontend's and the runtime's | Leave one |
| Lines of production code and test fixtures | Count | Go down |

The cost of the core design is that every contact change must reach the core, so
`ProfilesController` gets one method that saves a contact and updates the core together.

**Traps.** Startup must seed the contacts before the endpoint accepts connections. Otherwise a
contact that dials early is refused as unknown. A CLI contact that was only added must stay
undialed after a restart, because several system scenarios dial from one side.

**Tests.** The SEC-032 and SEC-050 tests both park `get_contact` and need rewriting. For
SEC-050, dial the origin from a target-only peer between prepare and commit and check that it
is refused. For SEC-032, check that strangers are closed while every frontend callback is
parked. The tests for a parked lookup from the network race plan (its C2 rows, and the
`shutdown_during_accept_lookup` scenario) retire with the callback. About twenty integration
test files name it, so do that edit in its own commit.

| # | Test | Kind |
|---|---|---|
| S20 | A contact that dials as soon as the endpoint is up is admitted | Guard |
| S21 | A renamed contact's new name appears in the next call message on the same session | Fails first |
| S22 | A contact connects while strangers keep the handshake limit saturated | New code |
| S23 | A contact whose `start_session` failed is still admitted when it dials | Guard |
| S24 | A chat followed at once by a goodbye is delivered | Guard, fails against the audit's SEC-049 fix |
| S25 | A throwing `callState` does not stop later events, which stay in order | Fails first |
| S26 | CLI acknowledgements still flow while chat output is stalled | Guard |

### Phase 5: a received attachment belongs to its message

Resolves SEC-004, SEC-021, SEC-025, SEC-036, SEC-046, SEC-051 and the rest of SEC-005 and
SEC-042.

**Change.**

1. Replace `files` and `_imageKeys` in `ChatStateController` with one entry per message that
   holds a record per attachment. A late save then completes a record nobody shows, two files
   with one name stay separate, and trimming a message frees everything it holds. Keep the
   newest 500 messages and the existing limit of 50 in-memory previews, dropping only the
   preview.
2. Move `sanitizeFileName` to a platform-neutral file, and use it for native saves, web
   downloads and the chat row. Remove control and bidi characters, replace the characters
   Windows forbids, handle reserved names, and shorten to 200 bytes keeping the extension.
   Keep U+200C and U+200D, which Persian, Indic scripts and emoji need.
3. Save with `File.create(exclusive: true)` and try "name (1).ext" on a collision. Delete a
   partial file when the write fails, and log the operating-system error without the path.
4. Add an auto-save budget of 200 files and 512 MiB per contact for as long as the app runs.
   Past it, the row shows "Not saved" and the bytes are dropped. A budget per call would reset
   whenever the contact calls again.

**Traps.** Fixing SEC-004 alone makes the first of two same-named rows open the second file,
so steps 1 and 3 ship together. The audit's `FileMode.writeOnlyExclusive` does not exist in
Dart. Counting files already in `Downloads/Telepathy` would permanently stop saving for
ordinary users. Reserve the budget before the first `await`, because deliveries overlap.

**Tests.** Four need changes. SEC-021 waits for 51 records and then requires at most 50.
SEC-046's widget test looks the row up by the name the fix changes. SEC-042 requires a save to
fail that will now succeed. SEC-005 should read the budget constant. SEC-024, SEC-051, the SEC-046
controller test and the chat widget fixtures need their `chat.files` lookups updated, and
`file_utils_native_test.dart:30` expects a double quote to survive. Run the SEC-025 test in Chrome in CI,
which today runs only the VM. Move the seven copies of the `path_provider` fake to
`test/support/`.

| # | Test | Kind |
|---|---|---|
| S27 | Two messages with one attachment name, delivered together, make two files, and each row opens its own | Fails first |
| S28 | A peer attachment named like a file the user sent leaves the user's row unchanged | Fails first |
| S29 | A failed write leaves no partial file | Fails first |
| S30 | Name table with reserved names, trailing dots, 255-byte names, emoji and joiners | Fails first |
| S31 | An attachment past the budget shows "Not saved", also after a second call, and another contact is unaffected | Fails first |
| S32 | Trimming the oldest message frees its record, and every remaining row still opens its file | Fails first |

### Phase 6: local input and the update check

Resolves SEC-022, SEC-023, SEC-024, SEC-027, SEC-035, SEC-055 and the form half of SEC-026.

**Change.**

1. Give the composer one budget of 50 attachments and one frame, less a reserve for text and
   names, and one bounded read used by picks and pastes. Today files between 8 and 50 MiB are
   accepted and then always fail to send. Delete both 50 MiB constants and the two copies of
   the rename code. Take one image format per clipboard item. Check the
   encoded size again after each read, because picks and pastes overlap.
2. Apply the 256-member limit in the room form, with a 256-character name limit. A saved room
   over the limit stays editable, so the user can remove members and join.
3. Derive a profile's peer ID from its key and ignore the stored value.
4. Open the constant releases URL from the update dialog and delete the `html_url` handling.
5. Describe the update check in `PRIVACY.md`, and skip it on the web, where there is nothing
   to install.

**Traps.** Refusing an oversized saved room on load deletes it at the next save
(`profiles_controller.dart:691`). Rejecting a profile whose ID does not match removes it from
the index, so the user loses an identity whose key is intact.

**Tests.** Keep SEC-022, SEC-024 and SEC-027. Give the clipboard fakes a stream, and size
SEC-022's count test so it stays under the byte budget. In SEC-023's control, assert the attached
bytes. In SEC-026, also check that an error is shown. Replace SEC-035's tests with a dialog
test on the opened URL. Delete SEC-047's and SEC-055's.

| # | Test | Kind |
|---|---|---|
| S33 | One clipboard image offered as PNG and TIFF attaches once | Fails first |
| S34 | Two picks that fit separately but exceed the budget together keep the first | Fails first |
| S35 | A paste of unknown size stops at the budget | Fails first |
| S36 | An oversized saved room survives a load and save | Guard |
| S37 | A profile with a mismatched ID keeps its key and contacts | Guard |

### Phase 7: validate audio where it enters

Resolves SEC-011, SEC-012, SEC-016 and SEC-029.

**Change.**

1. Add `AudioFormat` to `telepathy-audio` with private fields, a validating constructor and
   accessors, for 1 to 8 channels at 8 to 192 kHz. Build it from both headers and make
   `processor` accept only that type. Delete the placeholder header and repeated zero checks
   at `player.rs:781-799` and `:826-831`.
2. Count a malformed SEA or PCM frame as loss and continue. Log the first one and a total,
   because frames arrive about 100 times a second. Use wrapping arithmetic in `SeaLMS`,
   which panics debug builds on extreme values.
3. Bound the SIMD conversions by the shorter slice and finish the tail with the scalar code.
   Three other wrappers skip trailing samples today.
4. Parse a ringtone completely before playback starts, so a truncated file returns an error
   where `player.rs:793` slices it unchecked today. Then fall back to the bundled ringtone.
   The call is silent today.
5. Round WAV chunks down to whole frames. At seven channels the 480-sample chunk rotates the
   channels.

**Traps.** Keep the range out of `resampler_factory` and the encoder, which see local device
rates. The audit's snippets disagree at 8,000 Hz, which SEC-012's rejects and SEC-011's
control needs.

**Tests.** Replace the SEC-011 test, which needs the 1 Hz header to parse and copies the
production arithmetic. Keep SEC-012, SEC-016 and SEC-029.

| # | Test | Kind |
|---|---|---|
| S38 | Accept and reject table through the production parser, including 480-channel WAV, 240-channel SEA, truncated input and seven-channel WAV | Fails first |
| S39 | `wav_to_sea` rejects 65,535 channels | Fails first |
| S40 | Valid, malformed, valid plays two frames in order and counts one loss | Fails first |
| S41 | Each SIMD wrapper matches its scalar version at lengths 1, 7, 17 and 479 | Fails first |
| S42 | A rejected custom ringtone falls back to the default sound | Fails first |

### Phase 8: store the ringtone in application storage

Resolves SEC-030.

**Change.** `load_ringtone` returns the encoded bytes and writes nothing.
`set_custom_ringtone(Option<Vec<u8>>)` replaces `set_send_custom_ringtone` and validates them.
Dart stores the file in the application support directory, writing to a temporary file and
renaming it. The preference is saved only after conversion succeeds. This also fixes custom
ringtones on Android and iOS, where the working directory is read-only. On upgrade,
re-encode from the saved WAV path, or clear the setting with a notice. Regenerate the
bindings.

**Tests.** In the SEC-030 test, also check that the working directory gains no file. The
`RingtoneFile` helper in `offer_protocol.rs` needs valid SEA bytes and the new setter.

| # | Test | Kind |
|---|---|---|
| S43 | A failed conversion keeps the previous ringtone and preference and shows an error | Fails first |
| S44 | The setter rejects bytes that are not SEA | Fails first |
| S45 | Startup restores the stored ringtone, and re-encodes it when only the old preference exists | Guard |

### Phase 9: the call slot owns the web microphone

Resolves SEC-053 and SEC-054.

**Change.** Move the web input into the call slot, tagged with the generation that opened it,
so returning to idle drops it. The slot returns to idle in four places
(`call/slot.rs:265`, `:304`, `:363` and `:396`). Delete `clear_web_input` and the separate
mutex. In `web_audio.rs`, wrap the media stream and the audio context in types that release
them on drop, so every early return cleans up.

**Traps.** An outgoing call opens its input before it has a generation, so bind the input to
the slot inside the directory turn that acquires it, and check the generation on every later
install and take. Clearing the input at each negotiation exit can close a newer call's microphone.
Drop the input after releasing the slot lock, because dropping it calls into the browser.

**Tests.** Neither finding has a test. Write them in `system-tests/browser` and assert on the
tracks that `getUserMedia` returned.

| # | Test | Kind |
|---|---|---|
| S46 | After the callee declines, every track is `ended` | Fails first |
| S47 | After the caller hangs up while ringing, every track is `ended` | Fails first |
| S48 | After an accepted incoming call is cancelled during setup, every track is `ended` | Fails first |
| S49 | When `addModule` rejects, every track is `ended` and every context `closed` | Fails first |
| S50 | A call moved to a replacement session still sends audio | Guard |

### Phase 10: build and release inputs

Resolves SEC-003, SEC-007, SEC-008, SEC-010, SEC-020 and the useful part of SEC-002.

**Change.**

1. Add `--locked` to the clippy step (`ci.yml:47`), which gates the app builds, the system
   tests and releases. Add it to the entry points that run outside that gate, which are the
   Flutter test library build, `system-tests/build.sh`, `gen-certs.sh` and each
   `cargo install`. Use `--enforce-lockfile` on each CI `pub get`, and add an explicit one to
   the ARM64 build, which has none.
2. Pin actions outside `actions/` by SHA and let Dependabot update them. Call the
   preinstalled Inno Setup directly and drop its action.
3. Pin Flutter 3.50.1 for ARM64, which builds from the `stable` branch today, and pin
   `wasm-pack`, `flutter_distributor` and the Rust nightly.
4. Pass the tag and version through `env` at `release.yml:96` and `:112`.
5. Add the Gradle distribution checksum and delete the unused AGP 7.3.1 block.
6. Add the scheduled OSV scan you asked the audit to record, and update `serde_json` to
   1.0.157 or later.

**Traps.** Pin ARM64 Flutter before enforcing the Pub lockfile. Do not add a `cargokit.yaml`,
which silently moves the build back to Rust `stable`.

**Tests.** The enforced lockfiles are the check, so delete the tests for SEC-002, SEC-003,
SEC-008 and SEC-020, which match workflow text. One SEC-008 test never reads the workflow and
cannot pass. In the SEC-007 test, allow a trailing comment, which today makes it skip the
line, scan every workflow, exempt `actions/`, and check that it found at least one reference. Move the SEC-010 test out of the Rust
networking suite and cover the packaging step.

### Phase 11: test tooling and the relay handshake

Resolves SEC-014, SEC-015, SEC-017, SEC-034, SEC-038, SEC-044 and SEC-052.

**Change.**

1. Compile one hashed Python lock that includes Playwright, and use it at all three install
   sites. One of them is the release web job, which runs unhashed packages before it uploads
   the bundle that is published (`build-flutter.yml:207`).
2. Use one lock path under the user's home in all three launchers, and delete the `/tmp`
   keyring fallback in `run-linux-debug.sh`. Runs by two accounts on one machine are then no
   longer serialized and share one Compose project, which the documentation should say.
3. Upgrade the relay and DNS images to 1.6.0 or later, pinned by digest, and set
   `relay_urls` to every address clients dial. Turn off the public DHT in the test DNS
   server.
4. In a later commit, set `min_relay_protocol_version(V3)` in `endpoint.rs`, and bound the
   wait to come online at `endpoint.rs:169` with an error that names the relay's last failure.
   Without that, an old relay leaves the app at Starting with no explanation.

**Tests.** Merge the two lock tests, cover all three launchers, and run them unprivileged.
They skip as root today, and CI runs that suite as root. Extend the SEC-015 test to the other
two install sites. Give the SEC-017 test a control in which a V3 relay starts, because it
would pass if startup failed for any reason. Replace the literal `v1.0.2` assertions in the
contract test, and give the launcher tests a temporary home directory.

## Verification for every phase

- The phase's reproductions and "fails first" rows fail on the parent commit and pass with the
  change. Its guards pass on both and fail against the naive fix they describe.
- Tests move out of `sec/` and lose the `sec_` prefix when they land, and join the module for
  the behavior they cover, as pull request #144 organized the suite.
- `cargo fmt`, `cargo clippy -p <package>`, and the full unit and core integration suites. For
  Dart changes, `flutter analyze --fatal-infos --fatal-warnings`, `dart format .`,
  `cargo build -p telepathy_core --lib` and `flutter test test`.
- Stress runs of the core integration suite (`--stress-count 5`) for phases 1, 2 and 4.
- The full system suite through `run-privileged.sh` for phases 1, 2, 3, 4 and 11, and the
  browser suite for phases 1, 2, 4, 9 and 11.
- Regenerated bindings for phases 4, 6 and 8.
- Screenshots from `lib/mock_main.dart` for phases 5, 6 and 8.
- A `docs/solutions/` entry per root cause, held back with the findings, and updated entries
  in `docs/CONCEPTS.md` for Call Offer and Parked Accept Prompt.

## Decisions

The owner settled D1 to D6 on 2026-12-22. The other rows follow the recommendation.

| # | Decision | Outcome |
|---|---|---|
| D1 | When the findings become public | With the published stack, once all phases are built and reviewed locally |
| D2 | Delay after a declined call | 2 s, doubling to 60 s. The caller sees "declined" during it |
| D3 | Remove the contact lookup callback (phase 4) | Yes, provided it beats the callback on the measures in phase 4 |
| D4 | Chat limits | 64 KiB of text, 50 attachments, 1 KiB names |
| D5 | Largest room | 256 |
| D6 | Auto-save | Keep it on, with 200 files and 512 MiB per contact while the app runs |
| D7 | Messages kept per call | 500. Older ones disappear from the chat |
| D8 | Composer limit | One 8 MiB frame. Larger files need a streamed transfer, which is a separate feature |
| D9 | Require relay handshake V3 | Yes, once the test images are upgraded. Older self-hosted relays stop working |
| D10 | Update check | On by default for native, off on the web |
| D11 | `unsafe-eval` in the web CSP | Accept until `wasm_thread` is replaced |

## Not yet confirmed

- The prototypes covered core behavior on Linux. The `AwaitingRedrive` state (phase 1),
  enqueue-only writes (phase 2) and the removal of the lookup callback (phase 4) have not been
  prototyped.
- Whether the system-test DNS and relay listeners are reachable from other hosts (SEC-038).
- Whether `run-linux-debug.sh` works without its `/tmp` fallback on every developer machine
  (SEC-052).
- Whether Windows writes an alternate stream for a name containing a colon. The fix does not
  depend on it.
- Live browser track state after each exit in phase 9. S46 to S49 establish it.
- Whether the system and browser suites pass on the newer relay and DNS images.
- Whether anyone has a saved room of more than 256 members.

## Review record

Four reviewers each checked one cluster of findings against the source, and two more on
different models (Fable 5.2 and GPT-6.2 Sol) reviewed the draft. Their corrections are folded
in. The largest were these.

- The held `CallEnded` needed an owner. The draft released the slot first, so another call
  could start during the wait and then be ended by the late event.
- The draft refused connections over the handshake limit, which would have let strangers lock
  contacts out.
- Admission depended on `start_session`, which can fail and leave a saved contact refused.
- The draft published the findings before phases 10 and 11 had landed.
- Trace pruning works by name prefix and needed its own directory.

One suggestion was not adopted. Isolating the Compose project and ports for each run would
let two accounts test on one machine at once, which no current setup needs.

## Implementation record

Built on 2026-12-22 and 2026-12-23 as one stack on `master` @ `d08d378d`. The table lists it from the bottom up. The
finding records, this plan and the solution notes are on top, in `codex/security-13-records`. The outcome
of each finding is in the [audit's final status table](../findings/2026-12-19-security-audit/README.md#final-status).

| Phase | Branch | Pull request |
|---|---|---|
| 10 | `codex/security-10-build` | [#153](https://github.com/chanderlud/telepathy/pull/153) |
| 11 | `codex/security-11-tooling` | [#154](https://github.com/chanderlud/telepathy/pull/154) |
| 1 | `codex/security-1-consent` | [#155](https://github.com/chanderlud/telepathy/pull/155) |
| 2 | `codex/security-2-writes` | [#156](https://github.com/chanderlud/telepathy/pull/156) |
| 3 | `codex/security-3-content` | [#157](https://github.com/chanderlud/telepathy/pull/157) |
| 4 | `codex/security-4-admission` | [#158](https://github.com/chanderlud/telepathy/pull/158) |
| 5 | `codex/security-5-attachments` | [#159](https://github.com/chanderlud/telepathy/pull/159) |
| 6 | `codex/security-6-local-input` | [#160](https://github.com/chanderlud/telepathy/pull/160) |
| 7 | `codex/security-7-audio` | [#161](https://github.com/chanderlud/telepathy/pull/161) |
| 8 | `codex/security-8-ringtone` | [#162](https://github.com/chanderlud/telepathy/pull/162) |
| 9 | `codex/security-9-web-mic` | [#163](https://github.com/chanderlud/telepathy/pull/163) |
| 12 (added) | `codex/security-12-silent-peer` | [#164](https://github.com/chanderlud/telepathy/pull/164) |

### Coverage rows

The rows are those of the phase tables above.

| Row | Test |
|---|---|
| S1 | `a_call_moves_to_the_replacement_session_without_ending` (`accepted_offers.rs`) |
| S2 | `a_call_moves_to_the_replacement_session_without_ending` (`accepted_offers.rs`), `hanging_up_a_held_call_revokes_the_acceptance_silently` (`accepted_offers.rs`), `a_held_call_ends_once_when_the_caller_withdraws_it` (`accepted_offers.rs`), `a_held_call_ends_once_when_its_contact_is_removed` (`accepted_offers.rs`), `a_held_call_ends_once_at_shutdown` (`accepted_offers.rs`), `a_held_call_ends_once_when_nobody_redrives_it` (`accepted_offers.rs`). For a call that had not connected yet: `a_call_accepted_on_a_replaced_session_waits_for_its_offer`, `a_call_accepted_on_a_lost_session_ends_once_when_nobody_redrives_it`, `an_accepted_call_ends_once_when_its_contact_is_removed_during_setup`, `an_accepted_call_ends_once_at_shutdown_during_setup` (all `accepted_offers.rs`). Only the hang-up tests also replay the offer afterwards. |
| S3 | `a_session_lost_long_after_the_acceptance_ends_the_call_at_once` (`accepted_offers.rs`), for a session the peer reports lost and for one that was replaced |
| S4 | `a_replayed_offer_asks_again_after_the_call_setup_failed` (`accepted_offers.rs`) |
| S5 | `a_replay_on_the_session_reported_lost_cannot_take_the_call_over` (`accepted_offers.rs`) |
| S6 | `a_declined_contact_cannot_raise_the_next_prompt_at_once` (`accepted_offers.rs`), `offers_withdrawn_at_wire_speed_open_only_a_few_prompts` (`accepted_offers.rs`), `a_paused_contact_can_still_join_the_room` (`accepted_offers.rs`) |
| S7 | `redriven_offer_reconnects_a_callee_that_already_accepted` (`lifecycle.rs`), `offer_protocol_caller_keeps_its_offer_until_a_slow_replacement_arrives` (`offer_protocol.rs`). With the unchanged re-drive tests in `call/lifecycle.rs` and `call/negotiation_races.rs`. These two replaced tests that parked the contact lookup. |
| S8 | `an_acceptance_carries_over_to_each_replacement_once`, `an_acceptance_ends_with_its_call_a_hang_up_or_a_withdrawal`, `an_acceptance_expires_from_the_first_answer_however_often_it_is_carried` (all `slot.rs`), `an_offer_keeps_its_first_deadline_and_its_withdrawal_until_it_is_evicted` (`continuity.rs`). The second review round moved the acceptance into the call slot, and these tests with it. |
| S9 | `large_attachments_sent_at_the_same_time_both_arrive` (`chat.rs`), which compares names and bytes in both directions |
| S10 | `shutdown_does_not_wait_for_an_idle_peer_to_read` (`stalled_peer.rs`), `shutdown_does_not_wait_for_a_called_peer_to_read` (`stalled_peer.rs`), `shutdown_does_not_wait_for_a_room_member_to_read` (`stalled_peer.rs`), `shutdown_does_not_wait_for_a_deferred_candidate_to_read` (`stalled_peer.rs`) |
| S11 | `a_slow_peer_that_keeps_reading_gets_the_whole_frame` (`control_writer.rs`) |
| S12 | `the_goodbye_of_a_shutdown_reaches_the_peer` (`stalled_peer.rs`), `a_rejection_that_ends_the_session_reaches_the_peer` (`stalled_peer.rs`). The replacement goodbye is read by the glare tests that use `setup_scripted_prompt_glare` in `call/lifecycle.rs`. |
| S13 | `a_received_message_with_too_many_attachments_is_dropped` (`chat.rs`), `a_received_attachment_name_over_the_limit_drops_the_message` (`chat.rs`) |
| S14 | `a_message_at_every_limit_is_sent_and_received` (`chat.rs`) |
| S15 | `debug_output_describes_payloads_without_copying_them` (`messages.rs`) |
| S16 | `an_unexpected_message_from_a_room_member_is_traced_without_its_content` (`trace_file.rs`) |
| S17 | `old_trace_files_are_deleted_and_other_files_are_kept` (`logging.rs`), `a_trace_file_stops_growing_at_its_limit_across_restarts` (`logging.rs`) |
| S18 | `an_oversized_frontend_message_is_cut_between_characters` (`logging.rs`), `a longer entry is cut without splitting a character` (`console_test.dart`) |
| S19 | `a_room_at_the_member_limit_joins` (`lifecycle.rs`) |
| S20 | `a_contact_that_dials_before_the_endpoint_is_up_is_admitted` (`admission.rs`) |
| S21 | `a_renamed_contacts_next_call_message_uses_the_new_name` (`admission.rs`) |
| S22 | `a_contact_gets_in_while_strangers_stall_their_handshakes` (`admission.rs`) |
| S23 | `a_contact_whose_session_start_failed_is_admitted_when_it_dials` (`admission.rs`) |
| S24 | `a_chat_followed_at_once_by_a_goodbye_is_delivered` (`tests.rs`) |
| S25 | `observations after a throwing callback still arrive, in order` (`frontend_callbacks_test.dart`) |
| S26 | `stalled_chat_output_holds_back_chat_and_nothing_else` (`tests.rs`) |
| S27 | `two messages with one attachment name get a file each` (`chat_controller_test.dart`) |
| S28 | `a peer attachment leaves the row of a sent file with its name alone` (`chat_controller_test.dart`) |
| S29 | `a write that fails leaves no file, and its log omits the name` (`file_utils_native_test.dart`) |
| S30 | `names Windows reserves for devices are prefixed` (`file_name_test.dart`), `dots and spaces at the end are removed` (`file_name_test.dart`), `long names are shortened to 200 bytes in front of the extension` (`file_name_test.dart`), `letters, joiners and emoji are kept` (`file_name_test.dart`) |
| S31 | `a contact past the file limit saves nothing more, also in a new call` (`chat_controller_test.dart`), `a file that could not be saved says so, and cannot be copied` (`received_attachment_test.dart`) |
| S32 | `the oldest message goes with its attachment, and later rows keep theirs` (`chat_controller_test.dart`) |
| S33 | `one image offered in two formats is attached once` (`chat_paste_limits_test.dart`) |
| S34 | `of two files that fit alone but not together, the first is kept` (`chat_pick_race_test.dart`) |
| S35 | `an image of unknown size is read only up to the limit` (`chat_paste_limits_test.dart`) |
| S36 | `a saved room over the member limit survives a load and a save` (`profiles_controller_test.dart`) |
| S37 | `keeps its key, its contacts and its place in the list` (`profiles_controller_test.dart`) |
| S38 | `open_frame_source_accepts_supported_formats` (`player.rs`), `open_frame_source_rejects_unplayable_files` (`player.rs`), `seven_channel_wav_keeps_channels_in_place` (`player.rs`) |
| S39 | `wav_to_sea_rejects_unsupported_channel_count` (`player.rs`) |
| S40 | `output_processor_counts_malformed_sea_frame_as_loss_and_continues` (`processors.rs`) |
| S41 | `wide_conversions_match_scalar_at_every_length` (`processing.rs`) |
| S42 | `a rejected custom ringtone falls back to the default sound` (`sound_effects_test.dart`) |
| S43 | `a file that cannot be converted keeps the previous ringtone` (`custom_ringtone_test.dart`), `a ringtone that cannot be stored changes nothing` (`preferences_controller_test.dart`) |
| S44 | `offer_protocol_never_carries_a_ringtone_that_is_not_sea` (`offer_protocol.rs`) |
| S45 | `a selected ringtone is restored after its WAV file is gone` (`preferences_controller_test.dart`), `a ringtone chosen in an older version is converted again` (`preferences_controller_test.dart`) |
| S46 | `test_declined_call_releases_the_microphone` (`test_browser_calls.py`) |
| S47 | `test_hanging_up_while_ringing_releases_the_microphone` (`test_browser_calls.py`) |
| S48 | `test_caller_leaving_during_setup_releases_the_microphone` (`test_browser_calls.py`) |
| S49 | `test_failed_audio_worklet_releases_the_microphone` (`test_browser_calls.py`) |
| S50 | `test_call_moved_to_a_replacement_session_sends_audio` (`test_browser_calls.py`) |

### Deviations

- **Stack.** Phases 10 and 11 are at the bottom, because they change how the rest is built and tested. Phase
  12 was added for a defect found while phase 4 was built. A contact that connected and never opened its
  control stream held shutdown, a restart and an identity switch.
- **Phase 1, held calls wait until the acceptance expires.** The plan said 2 s. Over a relay the
  caller's side can take longer to finish the replacement, and `outgoing.rs` already waits for
  the offer's own deadline there. The wait therefore ends at most ten seconds after the user
  accepted, and only a session lost inside that window is held.
- **Phase 1, only declines pause at once.** Five existing tests redial after the caller withdrew
  or its session restarted, which is ordinary use. Declined and unanswered prompts pause for 2 s,
  doubling to 60 s. Prompts the caller gave up on start a pause with the third in a row.
- **Phase 1, one commit covers three review findings.** An accepted call that had not connected, a hang-up
  beside a hold and a replacement that ended a call in silence all follow from one rule about who releases
  the slot, so their fixes are not separable.
- **Phase 1, a different offer during setup gets `Busy`.** While an accepted call is still connecting on a
  replaced session, only its own offer can take it over. A held call already worked that way.
- **Phase 2, the limit on waiting bytes** also leaves 64 KiB for the small messages around one chat and one
  `Hello`. The final flush waits up to 1 s, after a deferred candidate has been allowed to take over.
- **Phase 3, the console limit** is 4,096 UTF-16 units, where the plan said 4 KiB.
- **Phase 4, admission takes two steps.** The plan had one `admit_peer` under one lock. An accept takes the
  peer's scope first and looks the contact up second. A removal or identity switch in between cancels the
  scope, and the directory then refuses the session.
- **Phase 4, no panic guard.** The bridge's fallible callback form returns a Dart exception as an error on
  native and web alike, so no callback panics. A failure of the accept prompt declines the call.
- **Phase 4, the CLI's `remove_contact`** lost its `stop_session` option and always ends the session.
- **Phase 6, the web app** also hides the update settings.
- **Phase 7, the 8 to 192 kHz range applies to files.** Putting it in `SeaFileHeader::validate`
  would have rejected a 384 kHz microphone in the audio test.
- **Phase 7, a file without one complete audio frame is rejected**, because it would play as
  silence without falling back to the default ringtone.
- **Phase 8, an old `ringtone.sea` is not imported**, because its origin is unknown. The WAV file is converted
  again. If that fails, or the stored ringtone does not decode completely, the setting is cleared and the user is
  told.
- **Phase 9, room joins and the audio test** open their microphone in `setup_call` too, so one path owns it.
  Three tests beyond the plan cover them and an input that opens after its call was replaced.
- **Phase 10, release packaging** moved into `package_release.sh`, so its test runs the script. The phase also
  carries the `skip ci` label and the comparison with `master`, and the ARM64 build moved into `ci.yml` to
  follow them. The OSV scan accepts the unmaintained `chrono` until June 2027.
- **Phase 11, the audit's tests for SEC-014 and SEC-015 were dropped.** They matched the text of the Compose
  file and the workflows, which the testing rules forbid. The digests and `--require-hashes` are the check.
- **Phase 11, the wait to come online** ends after 20 s once a relay has reported a failure. A network that is
  only slow keeps its endpoint. The images are at 1.7.0.

### Fixes from the review of the finished stack

Each fix is at the end of the branch that introduced the problem. Its test failed before the fix and fails
again when the fix is reverted.

| Branch | Problem | Test |
|---|---|---|
| `security-1-consent` | An accepted call that had not connected was neither held nor ended when its session was lost | The four tests for unconnected calls under S2, `another_offer_is_refused_while_the_accepted_call_still_connects` (`accepted_offers.rs`), `a_replaced_session_cannot_activate_the_pending_call` (`state.rs`) |
| `security-1-consent` | A hang-up beside the hold was lost | `a_hang_up_between_losing_the_session_and_the_hold_ends_the_call`, `a_hang_up_during_setup_on_a_replaced_session_ends_the_call` (`accepted_offers.rs`), `a_hang_up_wins_against_a_hold_and_a_redrive_in_any_order` (`held_call.rs`) |
| `security-1-consent` | A replaced session ended a call in silence, on the callee's side after ten seconds and on the caller's side always | S3, `a_caller_whose_active_session_is_replaced_hears_one_end` (`accepted_offers.rs`) |
| `security-1-consent` | An accepted offer competed with its prompt's passed deadline | `an_accepted_offer_outlives_the_deadline_of_its_prompt` (`accepted_offers.rs`) |
| `security-1-consent` | A removed contact kept its prompt pause | `a_removed_contact_starts_without_its_prompt_pause` (`state.rs`) |
| `security-2-writes` | A call could start on a session that only flushed its last messages | `a_start_is_refused_while_the_contacts_only_session_finishes` (`stalled_peer.rs`), `a_start_waits_for_a_finished_session_to_be_replaced_or_to_go`, `retirement_reports_a_call_the_session_never_placed` (`state.rs`) |
| `security-2-writes` | A re-driven offer ignored its deadline until it was written | `a_redriven_offer_that_is_never_sent_expires_with_the_first_one` (`stalled_peer.rs`) |
| `security-4-admission` | Two CLI contacts could share a peer, and removing one removed both | `a_second_contact_for_the_same_peer_is_refused` (`commands.rs`) |
| `security-5-attachments` | The name `/` was kept | `a name with nothing left becomes "attachment"` (`file_name_test.dart`) |
| `security-8-ringtone` | A ringtone too long to play was stored and sent | `a_ringtone_too_long_to_play_is_refused_when_it_is_chosen` (`ringtone.rs`) |
| `security-12-silent-peer` | A hang-up waited for the contact to open its stream | `a_hang_up_does_not_wait_for_a_contact_to_open_its_stream` (`stalled_peer.rs`) |

### Second review round

Eight reviews of the finished stack followed, two scopes by four models each. The fixes are again at the end of
the branch that owns the code. Every test failed before its fix, or fails when the fix is undone where the test
needs the new interface, and a mutation of each rule was caught.

Most of the consent findings had one cause: several paths reported the end of a call without having released it.
`CallSlot::end` is now the only way to end one, and says whether the frontend has to hear it. The acceptance
moved from the offer's record into the slot, where it cannot outlive its call. That replaced the calls that
revoked it on each exit.

| Branch | Problem | Test |
|---|---|---|
| `security-10-build` | The Cargokit runner and the installer scripts resolved Pub without a lockfile | None. Run by hand with a changed lockfile, which the old runner accepted and the new one refuses. The Windows script ran under Wine with a stand-in for Dart |
| `security-11-tooling` | A relay that was only slow ended the endpoint after 20 s | `relay_that_is_only_slow_brings_the_endpoint_online_after_the_deadline` (`endpoint/tests.rs`) |
| `security-11-tooling` | The documented test environments were in `/tmp`, one of them started as root | None, because it is documentation |
| `security-1-consent` | A replaced session reported the end of a call that went on on its replacement | `a_failed_setup_on_a_replaced_session_leaves_the_call_to_the_new_one` (`accepted_offers.rs`) |
| `security-1-consent` | A call the user hung up on during setup was answered and started its audio | `a_hang_up_during_setup_declines_the_accepted_offer`, `a_hang_up_during_setup_declines_the_offer_a_new_session_took_over` (`accepted_offers.rs`), `call_slot_does_not_activate_a_call_the_user_hung_up_on` (`slot.rs`) |
| `security-1-consent` | A late hang-up ended a newer held call | `a_late_hang_up_leaves_a_newer_held_call_alone` (`held_call.rs`) |
| `security-1-consent` | A call both sides placed ended with its session | `a_call_both_sides_placed_moves_to_the_replacement_session` (`accepted_offers.rs`) |
| `security-1-consent` | The answer to an offer that crossed the user's own call outlived a hang-up. Found while fixing the row above | `the_answer_to_a_crossed_offer_ends_with_the_users_own_call` (`state.rs`) |
| `security-1-consent` | A failed setup for such an offer left the user's own call with nobody to end it | `a_failed_setup_for_a_crossed_offer_ends_the_users_own_call` (`accepted_offers.rs`) |
| `security-1-consent` | A session error and the hold timer reported an end after a hang-up | `a_session_error_does_not_report_a_call_the_user_hung_up_on` (`state.rs`), `an_expired_wait_does_not_report_a_call_the_user_hung_up_on` (`held_call.rs`) |
| `security-1-consent` | A start that matched a call being hung up reported success | `a_start_is_refused_while_the_call_it_matches_is_ending` (`state.rs`) |
| `security-1-consent` | A connection waiting behind the old session answered an accepted offer with `Busy` | `a_call_moves_to_a_session_that_waited_behind_the_old_one` (`accepted_offers.rs`) |
| `security-1-consent` | A resumed call reported `Connected` again | `a_call_moves_to_the_replacement_session_without_ending` (`accepted_offers.rs`) |
| `security-1-consent` | An unanswered call ended in silence when its contact was removed, the directory drained, or the peer sent a malformed frame or an invalid answer | The four `an_unanswered_call_ends_once_*` tests (`accepted_offers.rs`) |
| `security-3-content` | A peer could fill the day's trace file with small unexpected messages | `a_peer_cannot_fill_the_trace_with_unexpected_messages` (`trace_file.rs`) |
| `security-4-admission` | An exception in the accept prompt ended the core on the web | `test_a_call_whose_prompt_fails_to_open_is_declined` (`test_browser_calls.py`) |
| `security-5-attachments` | A failed save kept its share of the contact's auto-save budget | `a failed save returns its share to the contact it was for`, `files still being saved count towards the size limit` (`chat_controller_test.dart`) |
| `security-5-attachments` | A failed or skipped web download was called downloaded | `a download the browser refused is not saved` (`received_attachment_web_test.dart`) |
| `security-5-attachments` | Fifty previews could hold 400 MiB. They now hold at most 64 MiB | `previews past the memory limit drop the oldest ones` (`chat_controller_test.dart`) |
| `security-6-local-input` | Pasted room text was decoded whatever its size | `room details far larger than any room are refused` (`room_format_utils_test.dart`) |
| `security-8-ringtone` | A failed preference write left the new ringtone in use under the old name | `a ringtone whose setting cannot be saved changes nothing` (`preferences_controller_test.dart`) |
| `security-8-ringtone` | A ringtone with a valid header and missing or damaged chunks was accepted | `offer_protocol_never_carries_a_ringtone_that_is_not_sea` (`offer_protocol.rs`) |
| `security-9-web-mic` | A failed worklet load kept its object URL | `test_failed_audio_worklet_releases_the_microphone` (`test_browser_calls.py`) |
| `security-12-silent-peer` | A call to a contact that never opened its stream rang until the user hung up | `a_call_ends_once_when_the_contact_never_opens_its_stream` (`stalled_peer.rs`) |

One existing test changed its expectation.
`race_call_negotiation_end_call_during_remote_hangup_teardown_ends_next_call_silently` waited for the end of a call
that both sides hung up on. The user hung up before the slot was released, so no end is reported.

**Not changed.**

- **Stalled handshakes.** Strangers that keep connecting can hold all 64 handshake places. Asking an address to
  retry before it takes one does not work here. iroh sends a handshake packet to every known address of a peer until
  it has chosen a path, and noq closes the connection when a retry token arrives from another address than the one
  it was issued for (iroh and noq 1.6.0). In a trial, one of 60 dials from a contact on three networks failed that way,
  and none without it. A relayed sender gains nothing from it either, because the relay has already checked its key.
- **SEC-008.** The ARM64 build's Ubuntu image, rustup installer and Flutter tag stay as they are, and so does
  Rust `stable` for `super_native_extensions`. The finding is recorded as fixed in part.
- **SEC-020.** The Cargokit inside `super_native_extensions` resolves its build tool without a lockfile. Only that
  package can change it, so this finding is fixed in part too.

**Accepted.**

- A chat over the limits is decoded before it is dropped. One 8 MiB frame of empty attachments takes about 48 MiB
  for that moment.
- Overlapping picks and pastes can each buffer up to the draft limit. Only the user can start them.
- Records that a peer causes by connecting, such as the one for a refused stranger, are not limited. Each costs the
  peer a connection attempt.

### Review of the second round's fixes

Fable and Astra then reviewed only what the second round had changed. They found three defects and one risk.
The tests below failed before the fixes, and a mutation of each rule in the app was caught.

| Branch | Problem | Test |
|---|---|---|
| `security-10-build` | Git checked out the Windows Cargokit runner with LF line endings, which can make `cmd.exe` miss a `call :label` | None. `.gitattributes` now gives `*.cmd` files CRLF |
| `security-5-attachments` | Flutter's image cache kept the file of a preview the chat had dropped | The three `the image cache lets go of the bytes of a preview` tests (`chat_controller_test.dart`) |
| `security-8-ringtone` | A failed choice could bring back a ringtone the user had removed, or fail to put the old one back on a full disk | `a removed ringtone does not come back when the next one fails`, `a full disk leaves the stored ringtone alone`, `a ringtone that cannot be put in place changes nothing` (`preferences_controller_test.dart`) |
| `security-12-silent-peer` | A call left to a waiting connection without a stream rang until the contact closed it, even after a hang-up | `a_call_left_to_a_silent_connection_ends_once`, `a_hang_up_ends_a_call_left_to_a_silent_connection` (`stalled_peer.rs`) |

The waiting connection now takes over as soon as the old session ends, with or without a stream. The wait for the
stream and the hang-up are then handled where every other session handles them. The new ringtone replaces the old
file only after the setting is saved, so undoing a failed choice writes no ringtone.

### Found by CI

| Branch | Problem | Change |
|---|---|---|
| `security-10-build` | The web job could not find the pinned `wasm-pack`. Cargo refreshes a restored registry index only for the first crate of a `cargo install` | One command per crate |
| `security-10-build` | The added deadline tests bring the Rust stress step to about 30 minutes | The job may take 60 minutes |
| `security-9-web-mic` | In a browser, the core's timers could stop. A call that lost its session then stayed on "Connecting" with the microphone open, which failed `test_caller_leaving_during_setup_releases_the_microphone` once | `wasmtimer` 0.4.6 |

`wasmtimer` 0.4.5, which `master` uses too, keeps a reference to its timer for each cancelled browser timeout until the
browser collects garbage. Above 20 references it no longer schedules the next deadline, and only an unrelated event
can then wake it. Logging added to that version showed it stop 19 to 20 s after the page loaded, in both runs that kept
the page open for 45 s. With 0.4.6 the count stayed at 2. No test forces this, because it depends on when the browser collects garbage.
Both manifests now require 0.4.6.

### Contact lookup compared with core admission

Phase 4 required the core design to win every row, and it did. Times are the median of five release-build
runs on one Linux machine over loopback. The browser build was not timed.

| Measure | Callback | Core |
|---|---|---|
| Frontend calls per incoming contact | 2 | 0 |
| Time to admit with 1, 100 and 1,000 contacts | 5.45, 5.69 and 7.30 ms | 3.22, 3.26 and 3.27 ms |
| Until the last of 50 simultaneous connections, 100 contacts | 132.40 ms | 11.60 ms |
| Time to admit while the frontend is busy, 100 contacts | 406.03 ms | 3.30 ms |
| Contact lists that decide | 2 | 1 |
| Lines of production code, net | | 2 fewer |
| Lines of tests and fixtures, net | | 836 fewer |

### Verification

All suites ran once more after the last fixes to the app and the core.

| Suite | Result |
|---|---|
| Rust main suite | 476 passed, 2 skipped |
| Core integration, stress without retries | 5 of 5 passes of 256 tests |
| `flutter test` | 581 passed, 2 skipped |
| `flutter test` in Chrome | 4 passed |
| System suite, one iteration | 120 passed, 3 skipped, no test was rerun |
| Browser suite | 12 passed |

The three skipped system tests are launcher tests, which cannot run as root. They pass as a normal user. Every
branch passes Clippy and `flutter analyze` on its own. A debug Linux build with the changed Cargokit runner succeeded.
The Windows, macOS, iOS and Android builds with it run first in CI.

### Open follow-ups

- Under heavy load a double dial can lose both paths at once. The caller's offer then goes to a dead session
  and times out after 12 s. It was seen once in 615 stress runs of
  `race_state_lifecycle_stop_session_during_active_call_emits_no_call_ended`, before any offer was received.
  The test passed 150 of 150 runs on `master` and on phase 1.
- If a session is lost in the moment between the user's tap on Accept and the core hearing of it, the core
  cancels the prompt and no longer waits for its answer. The app then stays on "Connecting" until the user
  hangs up. Found by reading the code, not reproduced.
- No browser test covers a call started on a session without a stream, because no peer in that suite can
  connect without opening one. The native test covers the release of the call slot, which closes the microphone.
- SEC-038 still needs a check from another host while the test services run.
- Trace files are still written below the working directory. In a directory that another account can write to, a
  link planted there would be followed. The app could pass its support directory to `rust_set_up`, as it does for the
  ringtone.
- If a peer's first valid SEA frame uses a different scale-factor width from the rest, all later frames count as
  loss. Only that peer's audio is affected.
