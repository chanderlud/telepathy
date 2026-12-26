# Session-side prototype

Built on `614213e1` in the worktree `/home/coder/workspaces/telepathy-worktrees/backend-audit-proto-session`, on a detached HEAD with one commit per item. Nothing was pushed. The commits are saved as patches in `phase3/proto-session/`, and every log named below is in `phase3/proto-session/logs/`.

## Results

Line counts come from `proto-session/count-lines.py`. A line counts as a test when its file is under `tests/`, is a `tests.rs`, or the line sits inside an inline `#[cfg(test)]` module. Production counts include comments.

| Item | Commit | Before | After | Production | Tests |
|---|---|---|---|---|---|
| SESS-03 crossed offers | `0bb79f18` | Room and direct call mixed in 96 of 300 real-app rounds. Two rooms mixed in 36 of 300. Five scripted tests failed 5 of 5 | 0 of 300 and 0 of 300, twice (at the item's commit and at the final commit). Twelve scripted tests pass 5 of 5 | +309 −90 | +810 −0 |
| SESS-09 idle step | `e908c001` | 27 of 320 real joins needed another dial. Keepalive before the offer ended the session 10 of 10. 28 of 1,131 and 19 of 1,405 room dials ended without the offer | 0 of 320, twice. 20 of 20 scripted runs pass. 0 of 1,126 and 0 of 1,445 dials ended without the offer | +109 −39 | +449 −7 |
| SESS-06 monitor | `75592843` | 194 late statuses in 400 restarts, all 20 runs failed. Both takeover tests failed 15 of 15 | 0 late statuses in 380 restarts over 19 runs. Both takeover tests pass 15 of 15. One further run failed before its assertion, see below | +129 −66 | +309 −6 |
| SESS-07 replacement wait | `0b4f7da9` | No reproduction exists. The finding is about cost | One directory turn per look, and a look only after a change | +89 −71 | +74 −1 |
| SESS-05, first step only | `3966e2a2` | Dead branch | Removed | +12 −33 | +9 −25 |
| SESS-04 one reader | `25f4ca25` | Two scripted tests failed 3 of 3 | Four scripted tests pass 3 of 3 | +89 −56 | +120 −2 |
| Total | | | | +737 −355 | +1,771 −41 |

The audit expected SESS-03 to add 155 to 230 lines and replace 205 to 285. The prototype replaces 90 and adds 309, of which 142 are the new decision module with 41 comment and blank lines. The outgoing negotiation moved one level left, which accounts for about 50 lines on each side of that file's count.

## SESS-03: crossed offers

### What was built

`session/negotiation/crossing.rs` holds the decision and no transport, slot or clock.

* `refusal_for(own, theirs)` compares the kind of call and the room hash on both sides. It answers nothing when both sides mean the same call, `Busy` when this side is in a room and the peer calls directly, and `Reject(Declined)` when the peer offers a room this side is not in.
* `Offering::on_message` is the state of a session waiting for the answer to its own offer. For a crossing offer it uses `refusal_for` and then the key order. It also classifies a stale answer, the peer's `Withdraw` of its own offer, and an acceptance that follows a refused crossing.
* The outgoing negotiation takes every message through `step_offering` first. The incoming negotiation uses `refusal_for` for a room offer, where it replaces the three-way `if` in `acquire_incoming_call_slot`.
* `peer_withdrew_offer` is the one handler for `Withdraw`, called from the idle loop and from the outgoing negotiation. It touches the peer's offer record, a parked prompt for that offer and a call held for it. A call this side offered is none of those.

Seven table tests in the module cover both key orders, direct and room intent, equal and different rooms, and matching and stale offer ids for answers and withdrawals. One of them runs both sides of every pairing and checks that exactly one side answers an offer for the same call and that both refuse an offer for another.

### What both users see when the kinds differ

| This user | The contact | This user sees | The contact sees |
|---|---|---|---|
| Calls the contact | Joins a room that lists this user | "Name is busy", once | Its room, without this user |
| Joins room A | Joins room B, each listing the other | Room A without the contact | Room B without this user |

Each side gets the answer the same offer gets when nothing crosses. A direct call to someone in a room already hears Busy from the slot, and a room offer to someone outside that room already hears `Reject(Declined)` and ends silently. With one rule the result no longer depends on which message was read first or on who has the lower key, and neither user is moved into a call they did not ask for. The user who is in a room keeps it, because a room is the call that occupies them.

### Apps on different versions

An older app gives way to any crossing offer when it sorts first, accepts it with `HelloAck` and then runs the call it meant itself. It ignores the crossing offer when it sorts last. The newer app therefore remembers that it refused a crossing offer. If the peer then accepts the newer app's own offer, the newer app sends `Goodbye` and ends its side, as busy for a direct call and silently for a room leg.

| Newer app | Older app | Older app sorts | Result |
|---|---|---|---|
| Direct call | In a room | first | Newer user hears "busy". The older app's room leg ends on the goodbye |
| Direct call | In a room | last | The older app never answers. The newer user's call rings for the 12 s offer window and ends with "did not respond", or the user hangs up |
| In a room | Direct call | first | The older app's call ends as a remote hang-up as soon as it starts. The newer app's room goes on without it |
| In a room | Direct call | last | The older user hears "busy". The newer app's room leg waits out its window silently |
| Room A | Room B | first | The older app's leg ends on the goodbye. Neither room shows the other user |
| Room A | Room B | last | The older app's leg ends on the refusal. The newer app's leg waits out its window silently |
| Same kind and room | | either | Unchanged on the wire |

Four scripted tests play the older app (`sess_03_an_older_app_*`) and check the newer app's messages, slot and events. What the older app does on receiving them comes from reading its code at `614213e1`: a room leg leaves on `Goodbye` in `room_handshake.rs`, and a direct call ends on `Goodbye` in `call/controller/mod.rs`. I did not run two real apps of different versions against each other. The test harness links one core, and the CLI needs the system-test network.

The second row is the weakest outcome. Ending the call at once when a room offer crosses it would remove the wait, at the price of sending a goodbye that a newer peer has no use for. I kept one answer per offer.

### Corrections to the design

* One function over `(local intent, remote intent, key order)` does not fit both paths. The idle loop has no offer on the wire, so key order means nothing there. The comparison is shared, and the key order belongs to `Offering`.
* Busy for a direct offer cannot be a pure decision in the idle loop. My first version looked up the room for every offer and answered Busy from the table, and `session::lifecycle::stale_session_with_fresh_replacement_does_not_send_busy` failed. A replaced session must leave a direct caller to its replacement, and only the directory knows that. A direct offer outside a negotiation still goes to the directory and the slot. Inside a negotiation the refusal checks `is_current` first.
* The acceptance after a refused crossing is new. The audit did not cover mixed versions.
* A `Withdraw` that arrives after this side gave way lands in the call controller, which already ends the call for it. Nothing changed there.

### Behaviour changes

* A crossing offer for another kind of call or another room is refused, where the lower key used to accept it.
* `Withdraw` while dialing no longer ends the user's call with "Received an unexpected message".
* A newer app ends a call that an older app accepted across kinds.

### Not done

The single executor and `NegotiatedLeg` type, a shared `validate_hello`, and the prompt that opens for a moment when the peer's direct offer is read by the idle loop while the user's own call to that peer is pending.

## SESS-09: a typed step for the idle loop

`session_inner` returns `SessionStep { Continue, LegFinished, Stop }`. `Continue` covers a keepalive either way, a withdrawal, a stale answer, a stale reconcile permit and an offer discarded before any negotiation. Every negotiation that ran maps to `LegFinished` or `Stop`. `SessionStep::keeps_session(room_only)` is the table, with a unit test.

### Corrections to the design

* Once routine traffic no longer ends a session that exists for a room member, something else has to end it when its room is gone. I added `RoomRegistry::no_longer_admits(peer)`, which resolves when neither the live room nor a join being published has the peer as a member, and one arm in the idle loop for such sessions. It waits on the room's own cancellation tokens, so there is no timer. Two unit tests cover it.
* I did not add the bounded wait for a first offer or carry the room generation. The membership check covers a room that ended. A member that connects and never offers keeps its session for as long as the room lasts.
* Every negotiation outcome still ends such a session, a refusal included, as before. Only routine traffic changed.
* A keepalive as the first frame of a dialed connection is legitimate, because the dialer's first write is what shows the stream to the listener. The dial probe counted those frames. It now counts connections that ended without the offer while the room was live, which is the same number on the old code, where the session ended right after that keepalive.

### Behaviour change

A session for an unsaved room member used to end on its first keepalive. It now lasts until its one leg ends or no room admits the member.

## SESS-06: the connection monitor

* The monitor is polled in the same future as `session_outer` and is dropped when that returns. No task is spawned for it.
* `DirectoryHandle::report_connected` decides and emits `Connected` in one directory turn, for the peer's current session, while that session is unfinished and the directory has not drained.
* The drain emits `Stopped` at the start of its own turn. Every `Connected` therefore comes before `Stopped` in the frontend queue or is never emitted.

One of 20 runs after the change failed before its assertion. A scripted contact's connection was refused right after a restart (`scripted_peer.rs:205`, "the server refused to accept a new connection"). I found no refusal in the 20 runs before the change and did not find the cause. No late status was recorded in any run.

### Corrections to the design

* The shared ordering gate is the directory itself. No new lock was needed.
* The cost is one directory turn per session per second. Reporting only a changed path would remove most of it. I left that out because a restored room predecessor has to report again with an unchanged path.
* `emit_outbound_status` and `emit_inactive` still decide in a turn and emit after it, so `Connecting` or `Inactive` could in principle follow `Stopped`. I did not observe it. The same shape would close it.
* The local drop guard for unwinding and the single epilogue were not built.
* A clean build with `CARGO_INCREMENTAL=0` of all targets passes, so the monitor inside the session future does not reach the query depth limit.

### Behaviour changes

* `Stopped` is emitted by the drain turn, a mailbox wait later than before.
* A replaced or finished session reports no status. A room predecessor that is restored reports again within a second. That last case is untested.

## SESS-07: the replacement wait

`DirectoryState::replacement_for(peer, session, claim_terminal)` returns `Replaced`, `Candidate` or `Wait(receiver)`, with the receiver subscribed in the same turn. Installing a candidate now signals the directory's change watch. `wait_for_pending_outgoing_replacement` loops over that operation and waits on the receiver, the end of the pending call and the deadline. `replacement_progress`, `has_candidate`, the handle's `claim_terminal_resolution` and the 10 ms constant are gone.

* A 500 ms grace period took about 50 turns and a 22 s wait about 2,200. Both now take one turn plus one per directory change for that iteration. I did not measure the mailbox.
* The candidate that a waiting call is left to takes on the call's end in the turn that found it.
* The session-error path waits only when the pending outgoing call is to this session's peer. It used to wait whenever any outgoing call was pending.
* The watch is the directory-wide one, so an unrelated change costs one extra turn.

The three existing integration tests for this wait pass unchanged. A new directory test registers a candidate after the look and checks the wake.

## SESS-05: candidates

I did the first step. `install` returns the lease, and `Admission::KeptExisting` with its branch in `bootstrap.rs` is gone.

The rest is not worth doing in this stack. After SESS-07 a waiting call already hears of candidate changes through the directory. What remains is deleting the second registry and the lease that edits it on drop. That rewrites more than 200 lines in the area with the most recorded races, needs its tests ported, and no reproduction asks for it. It fits better with the call-owner work, which changes who owns the pending call's end.

## SESS-04: one reader

`ControlReader` owns the framed receive stream and the messages a deferred candidate read ahead. `SessionIo.recv` is that reader, so the idle loop, both negotiations, the direct call controller and the room leg all read through `next()`. The candidate uses `read_ahead`, `hold`, `held_offer` and `forget_held`. `read_session_message` and the buffer field on `SessionIo` are gone.

It is worth doing because it is small and closes the class by type. It is not urgent, because no current app writes the frames that trigger it. The deadline of a buffered offer still travels beside the reader, and a withdrawal as the first frame a candidate sees is unchanged. A buffered room offer is untested.

## Existing tests changed

No integration test in the repository was changed, and no assertion was weakened.

| Test | Change | Why |
|---|---|---|
| `directory/tests.rs`, three calls | `drain()` became `drain(\|\| {})` | The drain takes the announcement it emits in its turn |
| `directory/state.rs`, `retirement_waits_for_an_aborted_candidate_and_ends_its_call_once` | `claim_terminal_resolution` became `replacement_for(.., true)` | The claim is part of the one operation |
| `directory/candidates.rs`, eight calls | `try_install(..).expect(..)` became `install(..)` | Installation cannot fail |
| `directory/candidates.rs`, `pending_session_candidates_are_bounded_and_cancel_to_completion` | `try_install(..).is_some()` became `!install(..).is_cancelled()` | The `Option` it asserted on is gone |
| `call/controller/tests.rs` | One import added | The controller no longer imports `read_message` |

The reproductions changed in two places. The SESS-03 scripted tests now assert the exact answer for both key orders, and allow the room offer the dialing member repeats. The SESS-09 dial probe counts connections that ended without the offer.

## Final checks at `25f4ca25`

| Check | Result | Log |
|---|---|---|
| `cargo fmt --all -- --check` | clean | |
| `cargo clippy --workspace --all-targets` | no warning in `telepathy_core` or `telepathy-cli`. Ten warnings in `telepathy-audio`, which I did not touch | `final-clippy.log` |
| Clean build, `CARGO_INCREMENTAL=0`, all targets | passes | `final-clean-build.log` |
| Main suite, retries off | 488 passed, 2 skipped | `final-main-suite.log` |
| Core library tests with `--features native`, retries off | 275 passed, 2 skipped | |
| Core integration suite, retries off, `--stress-count 3`, run twice | 827 of 828, then 828 of 828 | `final-integration-stress3.log`, `final-integration-stress3-second.log` |
| Real-app probes, `-j 1` | SESS-03 0 of 300 and 0 of 300. SESS-09 0 of 320, and 0 of 1,139 and 0 of 1,508 dials. SESS-06 0 late statuses in 100 restarts | `final-*.log` |

The stress runs leave out the six long probes, which run alone above. One of them spins 60 threads for half a minute and would disturb the rest. I did not run the system tests or a wasm build.

The one failure was `room::lifecycle::room_reconcile_discards_stale_generation_after_teardown`, an existing test that this stack does not change. It leaves a room while a room dial launched a moment earlier is in its QUIC handshake, and expects the cancellation to win. In the failed run the dial reached the peer 0.5 ms before the room ended and connected 7 ms later. In a passing run the room ended 0.3 ms before the dial arrived. Run alone 40 times, the test passed 40 of 40 at `614213e1` plus SESS-03 and 40 of 40 at the final commit (`flake-base.log`, `flake-final.log`). I found nothing in this stack on that path, and I cannot rule it out from one failure.

## What remains

* Two real apps of different versions for SESS-03.
* The refused connection in one SESS-06 run, and the one failure of `room_reconcile_discards_stale_generation_after_teardown` under the full parallel suite.
* `Connecting` and `Inactive` emitted after their turn.
* A bound for a room member that never offers.
* SESS-01, SESS-02 and SESS-08, which belong to the call-owner prototype. This stack leaves `call/slot.rs`, `directory/held_call.rs` and `directory/prompts.rs` untouched. It does change one line in `call/controller/mod.rs` and the candidate loop in `bootstrap.rs`.
* `docs/CONCEPTS.md` and a solution document for the crossing rule.

## Which items to merge

1. **SESS-09.** The smallest change, for a fault that real apps hit in about one join in twelve. It has no wire effect.
2. **SESS-03.** It removes a state where two users are shown connected in different calls. It changes what users see and needs a decision on the 12 s case against older apps.
3. **SESS-06.** It fixes a contact shown online without a session. Decide first whether one turn per session per second is acceptable or whether to report only changes.
4. **SESS-07** and **SESS-05 step one.** Cheap and independent. SESS-07 depends on nothing else here.
5. **SESS-04.** Merge when convenient, before or with the call-owner work, since both touch the controller's read.

The rest of SESS-05 should wait for the call owner.

## Files

* `phase3/proto-session/0001` to `0006-*.patch` apply in order on `614213e1`.
* `phase3/proto-session/run.sh` and `run-archive.sh` run a filter without retries, from the worktree or from a nextest archive. An archive built with `cargo nextest archive` lets a baseline run while the source changes. I deleted the four archives I used, about 500 MB each.

## Mixed versions and system tests

This section reports the second round of work. It supersedes three statements above: the 12 second case in the SESS-03 table, the acceptance rule ("the newer app remembers that it refused"), and the cost of one directory turn per session per second in SESS-06. The worktree is now at `e7f3a4ce`, twelve commits on `614213e1`. The matrix below ran at `5492f387`, one commit earlier. The patches in `proto-session/` were regenerated.

### Method

* Two CLI builds, in separate target directories. `bin/telepathy-cli-base` is built from a `git archive` of `614213e1` in `proto-session/old-src`. `bin/telepathy-cli-final` is built in the worktree.
* `system-tests/tests/test_mixed_versions.py` drives one CLI of each build in two network namespaces over the Compose relay, with the privileged runner, because user namespaces are blocked in this workspace. It is skipped unless `system-tests/mixed-versions.json` names the binaries. The configuration I used is saved as `proto-session/mixed-versions.json`.
* Each client delays what it sends by 15 ms, and the two commands of a round start within 7.5 ms of each other, so the offers cross on the wire in nearly every round.
* A configuration is a scenario, a pair of builds for users A and B, and a key order. Each ran 100 rounds. A round records every call state and prompt each user was told with its time, the acks, and the crossing events each CLI logged. "Agree" means both users end in a state that fits the other's.
* Eight scenarios, four pairings and two key orders give 64 configurations and 6,400 rounds per run. I ran the whole matrix at `25f4ca25` (the first report's commit, `proto-session/mixed-first/`) and at `4c2d9ed7` (the final production code, `proto-session/mixed-final2/`). `summarise-mixed.py` and `mixed-table.py` print the results.

### Crossed offers for different calls, final code

A calls B directly while B joins a room that lists both. Times are from the first command to the last thing either user was told.

| A | B | A sorts | Agree | Median ms | What the users were told |
|---|---|---|---|---|---|
| base | base | first | 0 of 100 | 37 | A in a direct call, B in a room that shows A |
| base | base | last | 0 of 100 | 36 | The same |
| new | new | first | 100 of 100 | 21 | A "bob is busy". B in its room without A |
| new | new | last | 100 of 100 | 20 | The same |
| new | base | first | 100 of 100 | 20 | The same. At `25f4ca25` this was "bob did not respond to the call" after 12,007 ms in 99 of 100 rounds |
| new | base | last | 100 of 100 | 50 | A "bob is busy". B's room shows A and then drops it |
| base | new | first | 100 of 100 | 35 | A is told Connected and then that the call ended. B in its room without A |
| base | new | last | 100 of 100 | 35 | A "bob is busy". B in its room without A |

A and B join two different rooms that list both.

| A | B | A sorts | Agree | Median ms | What the users were told |
|---|---|---|---|---|---|
| base | base | either | 0 of 200 | 36 | Each room shows the other user |
| new | new | either | 200 of 200 | 8 | Separate rooms |
| new | base | first | 100 of 100 | 8 | Separate rooms |
| new | base | last | 100 of 100 | 52 | B's room shows A and then drops it |
| base | new | first | 100 of 100 | 52 | A's room shows B and then drops it |
| base | new | last | 100 of 100 | 8 | Separate rooms |

Every row of the first report's mixed-version table held with two real builds. Two apps at `614213e1` ended in different calls in every crossing round.

### Ordinary use

| Scenario | Agree, each of the eight configurations | Median ms, range over the configurations |
|---|---|---|
| A calls B, B accepts, A hangs up | 100 of 100 | 36 to 36 until both are connected |
| Both join the same room at once | 100 of 100 | 37 to 37 |
| A calls, hangs up once connected and calls again | 100 of 100 | 37 to 37 for the second call |
| A hangs up while B rings, then calls again | 100 of 100 | 18 to 18 until B's prompt closes |

The outcome and the time are the same for base with base, new with new and both mixtures, in both key orders.

### Withdrawals while dialing

Both users call at once and A hangs up before its call is answered.

| A | B | A sorts | Agree | What the users were told |
|---|---|---|---|---|
| base | base | first | 0 of 100 | B "Received an unexpected message from alice". A is shown a call B is not in |
| base | base | last | 0 of 100 | B's call connects and ends. A is shown a call B is not in |
| new | new | first | 100 of 100 | Both connected, on B's call |
| new | new | last | 100 of 100 | Both are told Connected and then that the call ended |
| new | base | first | 0 of 100 | As base with base. The older B ends its own call on the withdrawal and tells nobody |
| new | base | last | 100 of 100 | Both are told Connected and then that the call ended |
| base | new | first | 100 of 100 | Both connected |
| base | new | last | 100 of 100 | Both are told Connected and then that the call ended |

B calls A, and B hangs up at the moment A declines and calls back.

| A | B | Agree | What the users were told |
|---|---|---|---|
| base | base or new | 0 of 400 | A "Received an unexpected message from bob". B is shown a call A is not in |
| new | new or base | 399 of 400 | Both connected. In one round B's hang-up caught the call back |

### A fault the harness found

When both users call at once and one hangs up inside the crossing window, one user is left in a call the other is not in. It happens between two apps at `614213e1` in 200 of 200 rounds, in both key orders, and at `25f4ca25` it still happened when the user who hung up sorts last. The call was still up after 30 s in each of the 15 sampled rounds I checked.

The side that gives way to the peer's offer drops its own offer without telling the peer. If the peer withdrew its offer in the meantime, it sees that dropped offer as a new call, accepts it, and nobody is on the other end. The final code closes it from both sides:

* `VoidOffers` on the session remembers an offer dropped by giving way. An acceptance of it is answered with `Goodbye`.
* A direct call that answers the peer's offer ends when the peer answers an offer of this side's instead, because that answer shows the peer gave way.

Two cases remain where the older app is the one at fault and the newer one is told nothing (rows "new, base, first" above and the call back with an older A). A callee that has answered learns that the caller is gone only when it is told.

### The 12 second case

I recommend ending the call at once, and implemented it.

| Version | Newer app calls, older app in a room ignores it | Newer app against newer app |
|---|---|---|
| Keep (`25f4ca25`) | "did not respond" after a median of 12,007 ms, 99 of 100 rounds | "busy" after 36 ms |
| End at once (`4c2d9ed7`) | "busy" after 20 ms, 100 of 100 rounds | "busy" after 21 ms |

* A room offer from the peer proves the peer is in a room. In 200 of 200 rounds a newer peer answered Busy, so waiting for its answer changed nothing but the time.
* An older peer that sorts last never answered in 99 of 100 rounds.
* "Busy" is also the accurate message.

The same rule now applies to a room leg. The logs showed that a room leg which had refused a crossing offer stayed in its negotiation for the whole 12 s window, 11 s after its room had ended. The idle loop, which places the user's next call on that session, does not run during a negotiation. Both offers now end when they are for different calls. This side sends the refusal and a `Withdraw` of its own offer, and marks its own offer void.

That removed the "refused crossing" flag and the `AcceptedAcrossKinds` step from `Offering`, which no longer has mutable state. A late acceptance from an older app is answered from the idle loop through `VoidOffers`. An older direct caller that accepted a room offer ends its call on the `Withdraw` alone, which is why its row above dropped from 54 ms to 35 ms.

### SESS-06 reports only changes

Commit `ff1201e9`.

* The monitor still samples every second for latency and bandwidth. It asks the directory to report only when the path differs from the one it last offered, or when the session is marked unreported.
* The directory marks a session unreported when it publishes it, which covers a restored room predecessor, and when it tells the frontend another status for the same peer.
* `Connecting` and `Inactive` are now decided and emitted in a directory turn as well, which closes the gap the first report listed. Every session status is ordered against `Stopped`.
* `room::lifecycle::sess_06_a_restored_room_session_reports_its_connection_again` is the missing test. It checks one report, none for 2.5 s, one from the replacement, one from the restored session and none after.
* In the system-test logs a base CLI printed Connected every second and the final CLI printed it once.

One system test failed with this change until a request for an already connected contact was made to report again, see below.

### System-test suite

Run once on the final commit with the privileged runner: 119 passed, 67 skipped, 1 failed after its two reruns, in 257 s. 64 of the skips are the mixed-version configurations, which skip without their configuration file.

The failure is `test_session_remove_contact_with_parked_outgoing_dial[iter-0-clean]`. Run alone for six iterations it passed 6 of 6 on the base and failed 6 of 6 on that commit.

The cause is the change to SESS-06. The test parks a dial to carol, removes bob, releases the dial and then waits 12 s to see that no session for bob appears. The session to carol connects and reports during that wait. The test then sends `start_session` for carol and waits for a Connected status after it. The base sent one every second. The change sent none, because nothing had changed.

Who relies on repeated Connected events:

* Flutter does not. `state_controller.dart` keeps the last status per peer in a map and clears the map when the manager stops. Nothing reads how recent a status is.
* The CLI only forwards events.
* This system test is the only test. The other waits for Connected in the system tests and in the core integration suite follow a new session, and they pass.

The test does pin something a frontend can reasonably expect: asking to connect to a contact gets an answer, also when the contact is already connected. The fix keeps that and adds no periodic turn. A request for a contact that already has a session marks that session unreported in the turn the manager already takes to look it up, and the monitor reports once at its next sample (`DirectoryState::report_session_again`, commit `e7f3a4ce`, 24 lines with its unit test). With it the test passes 6 of 6. I did not rerun the whole system suite after this fix.

### Final checks at `5492f387`

* `cargo fmt --check` and `cargo clippy` for `telepathy_core` and `telepathy-cli` are clean.
* Core integration suite, retries off, once: 279 passed, without the six long probes.
* Core library tests with `--features native`: 275 passed.

### Lines

`count-lines.py` over the twelve commits gives production +993 −442 and tests +2,750 −157. The tests include 631 lines of Python for the mixed-version rounds.

### Existing tests changed in this round

None. The scripted SESS-03 tests from the first round were rewritten for the new rule, and three were added for the dropped-offer cases.

### Not finished

* The whole system suite after the last fix. Only the failing test was rerun, on the base and on the final commit.
* At the final commit I did not rerun the main suite, the integration suite at `--stress-count 3`, the clean `CARGO_INCREMENTAL=0` build, or the 300-round in-process probes for SESS-03, SESS-09 and SESS-06.
* The two one-sided cases with an older app at fault.
* In 1 to 3 of 100 rounds of the call-back scenario, a decline followed at once by a call was taken as accepting the offer, in every build. That belongs to the prompt work.
* `docs/CONCEPTS.md` does not yet describe the crossing rule or void offers.

### Files added in this round

* `proto-session/0001` to `0012-*.patch` apply in order on `614213e1`.
* `proto-session/bin/` holds the two CLI builds the matrix used, and `telepathy-cli-new` from `25f4ca25`, about 380 MB each. `proto-session/system-runs/` holds the runner's artifacts for each run.
* `proto-session/system-run.sh` waits for the account's Compose lock and runs pytest with the privileged runner.
