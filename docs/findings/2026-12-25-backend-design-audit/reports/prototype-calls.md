# Prototype: one owner for the direct call

**Read [After review](#after-review) first.** An independent review found a live regression and several weaker guarantees in the version described here. That section has the fixes, the new numbers and a revised judgement. Everything before it is as the review saw it.

Implements `design-call-owner.md` steps 1 to 8 on `614213e1`. Ten local commits on a detached HEAD in `backend-audit-proto-calls`, saved as `proto-calls/0001` to `0010`. Nothing was pushed. Paths below are relative to `rust/telepathy-core/src/internal/`.

**Result.** It works, and it is worth doing as far as it was taken here. All five reproductions pass, production code shrinks by 995 lines, and the design needed ten corrections, two of which would have been bugs. Three things stand between this and a merge: a run in a browser, the system tests, and a review of the behaviour changes.

## Reproductions

| Reproduction | Base | Now | Closed by |
|---|---|---|---|
| CALL-01, offer withdrawn after an inbound replacement | fails | passes | step 1 |
| CALL-07, dropped audio test keeps the slot (test added here) | fails | passes | step 3 |
| SESS-02, held call resumes without its acceptance | 19,684 of 40,000 | 0 of 120,000 | step 6 |
| SESS-01, accepted while parked, no offer follows | fails | passes | step 7 |
| SESS-01, accepted while parked, caller withdraws | fails | passes | step 7 |
| SESS-01, hang-up after accepting a parked prompt | `end_call` 5.0 s, next call refused | passes, bound is 2 s | step 7 |

## Checks at the end

| Check | Result |
|---|---|
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets`, then each package | exit 0, the only warnings are in `telepathy-audio`, which I did not touch |
| Main suite, retries off | 452 passed, 2 skipped |
| Core integration suite, retries off, `--stress-count 3` | 3 of 3 iterations, 266 tests each |
| Call tests, retries off, `--stress-count 10` | 10 of 10 iterations, 110 tests each, on the final commit |
| wasm target, `cargo check` with the flags of the web build | compiles. Not run in a browser |
| Six mutations of the slot | each caught by at least one unit test |

The integration run came before a last change to one test's assertion, which the call stress covers. No production code changed after it.

**Two failures I could not tie to a change.** Each happened once in a full run on a loaded machine, and neither came back in the later full runs. I did not measure either on the base.

- `call_on_deferred_same_identity_candidate_starves_without_reader`, in the step 2 run. The callee never logged the offer. It then passed 40 of 40 in isolation.
- `repeated_readiness_waits_follow_identity_changes_without_duplicate_starts`, in the step 3 run. It shuts down as soon as the runtime is ready, which can precede `Active`.

## Measured lines

Counted by `proto-calls/logs/count.py`, which separates `#[cfg(test)]` items and test files from production. "Code" leaves out blank and comment lines.

| Step | Production | Net | Net code | Tests, net |
|---|---|---|---|---|
| 0. Reproductions | 0 | 0 | 0 | +253 |
| 1. Close the orphan | +115 / -5 | +110 | +92 | 0 |
| 2. Infallible slot, dead variants | +297 / -531 | -234 | -232 | -426 |
| 3. Audio-test lease | +38 / -40 | -2 | -6 | +35 |
| 4. One end | +261 / -361 | -100 | -81 | +84 |
| 5. Carry the id | +418 / -480 | -62 | -68 | -12 |
| 6. Held phase | +215 / -410 | -195 | -138 | -10 |
| 7. Ringing owns the prompt | +751 / -1,191 | -440 | -322 | -602 |
| 8. Retype | +946 / -1,018 | -72 | -28 | +53 |
| Two more integration tests | 0 | 0 | 0 | +61 |
| **All, against the base** | **+1,689 / -2,684** | **-995** | **-783** | **-564** |

The rows do not add up to the last one's gross figures, because later steps rewrite lines of earlier ones. The design expected about -650 to -800 against +500 to +650. The larger net comes from step 7, where most of the negotiation's prompt handling went away, and from step 2.

| File, production part | Before | After |
|---|---|---|
| `call/slot.rs` | 805 | 1,090 |
| `directory/state.rs`, `mod.rs`, `continuity.rs` | 1,845 | 1,462 |
| `directory/prompts.rs`, `held_call.rs` | 449 | 0 |
| `session/negotiation/` | 1,422 | 1,223 |

`slot.rs` grew. It now holds what six stores held, and it is the file a reader has to understand.

## The disputed point: emit under the lock

**Settled. The end is emitted while the slot is locked, and only the web microphone closes after it.**

- *It is safe.* `FrontendEvents::emit` takes its own start-up mutex, may spawn the dispatcher once, and sends on an unbounded channel. It never waits, never runs a callback and never calls into the slot. A frontend that reacts on another thread waits for the lock and then finds the slot free.
- *It matters.* One test lets a second call wait for the slot and connect as soon as it is free. With the end emitted under the lock, 0 of 100,000 rounds were out of order. Emitted after the lock, 577 to 2,000 of every 20,000 rounds were, in all five runs. The test makes the next call connect at once, so these are not field rates.
- *Rooms had a wider window.* A room freed the slot, joined its statistics task, and only then reported its end. It now reports as it frees the slot.
- `Connected` is emitted under the lock too, so a call the user already hung up on never reports it.

The test is `a_calls_end_is_heard_before_anything_of_the_next_call` in `call/slot/tests.rs`.

## Corrections to the design

**Would have been bugs**

1. **A `watch` for the answer plus `listening: Option<Uuid>` can lose an acceptance.** The user can accept between the moment a negotiation stops waiting and the moment it clears `listening`. The call would then belong to a session that has left. I used one oneshot per listener. The outcome is sent under the lock, and whether it was received decides who has the call. The leaving negotiation closes its receiver and looks once more. A race test covers this.
2. **`Active` has to know its session.** An offer that crossed the user's call can be accepted on a session that is then replaced. If the call goes active through the user's own offer, a rule that compares only the acceptance's session would never end it.

**Simpler than designed**

3. **No offer rides `Dialing` with a prompt.** The verification report says declining such a prompt does not stop the dial. That state cannot last today, because the pending start permit answers the prompt at once. A crossing offer is consent, so it is accepted without a prompt.
4. **No `Permit` and no `Authority`.** The phase knows which session carries the call, and the directory knows whether a session was replaced. Together they give all three authorities.
5. **`hung_up` belongs to `Active` only.** Any other call can end at once, and its negotiation finds it gone. This removes `end_unplaced_calls` and the duty to end a hung-up call later.
6. **A start that finds a ringing call accepts it in the same turn.** The accept permit and `StartPermitUse` go.
7. **The undo path for abandoned reservations goes.** The prompt's own task now bounds an abandoned ringing call. An accepted call whose session task dies is still unbounded, as it was before.

**Different from the text**

8. The ring timer belongs to the prompt's task, not to `reserve_incoming`. That task also opens the prompt, so no frontend code runs in a directory turn. Step 1 could not remove the release after a hang-up, because the timer alone would have made `end_call` wait.
9. A second offer from the same peer must be a new call. With the old id, the first prompt's late `false` would decline the second prompt.
10. `AudioTest { end }` cannot absorb the registration, which exists before the test takes the slot.

## Behaviour changes

| Change | Before |
|---|---|
| A prompt stays open when the caller's dial replaces the session, and moves to the new one | Cancelled, then opened again. If the caller restarted, its old prompt can now stay up to ten seconds |
| Accepting a parked prompt holds the call | The answer was lost |
| Declining a parked prompt refuses that offer when it arrives | The user was asked again after the pause |
| Hanging up a call that is not active frees the slot at once, and the next start works | `end_call` waited for the negotiation, up to 5 s for a parked prompt |
| Accepting just as the prompt closes gives one `CallEnded` | The app stayed on "Connecting" |
| A withdrawal ends an accepted call that has not connected | The call went on until its session ended |
| A new offer from the same peer replaces the ringing call | It reused the call's generation |
| A crossing offer opens no prompt | One opened and closed at once |
| An offer withdrawn before its prompt reached the frontend never shows one | It opened and closed at once |
| A session error leaves an active call to its controller | By reading, it could free the slot before the audio had stopped |
| Contact removal and drain end an accepted, unconnected call directly | Its negotiation ended it later |
| The overlay hides before the call's end is reported | After |

No wire, storage or public FRB signature changed on purpose. I did not regenerate the bindings.

## Tests changed

**Behaviour changed on purpose**

- `stale_incoming_owner_cannot_release_replacement_matched_generation`: the prompt stays open after the replacement, and the next offer gets a new generation.
- `a_start_is_refused_while_the_call_it_matches_is_ending` is now `a_hang_up_frees_the_slot_for_the_next_start_at_once`.
- `absent_session_releases_incoming_but_not_outgoing_ownership` is now `retirement_leaves_a_ringing_call_to_the_callers_next_session`. The outgoing half described a state that no longer exists.
- `start_matching_a_pending_offer_answers_only_that_offer`: checks the prompt's outcome instead of a permit.
- `take_valid_none_generation_requires_pending_slot_for_peer`: removed with prompts on the user's own call.

- `offers_withdrawn_at_wire_speed_open_only_a_few_prompts`: still requires exactly three prompts to be granted, but accepts that fewer reach the frontend. A stress run found this, 1 failure in 10 iterations.

**The function under test is gone, the rule is kept**

- The 32 `call_slot_*` tests became five: a table of who gets the slot, a table of stale ids, and one each for calls nobody answered, waiting on a release and hanging up. One of the 32, a 1,024-round loop, was sequential despite its threads.
- The other six `prompts.rs` tests and one of the three `held_call.rs` tests are covered by the new prompt and held-call tests. The other two kept their names.

**Smaller edits**

- About 40 integration call sites lost an `unwrap` in step 2.
- `end_messages.rs` and `error.rs` lost the rows for the eight deleted error variants.
- The SESS-01 helper now waits for `AwaitingRedrive`. It asserted `PendingIncoming` right after the accept, which became a race once the answer was applied at once. A stress run found it.
- The SESS-02 probe was ported to the new functions. It still re-drives around the expiry.

## What remains

- **Not run:** the browser suite, the system tests, Flutter tests, and builds for Windows, macOS, iOS and Android. The microphone's ownership compiles for wasm and is otherwise unproven.
- **Steps 2 to 7 do not compile for wasm on their own.** A `?` in web-only code of `internal.rs` was fixed only in step 8. Move that line into step 2 before splitting this into pull requests.
- **Row 6 on `Dialing` is not done.** A `Withdraw` read while the app waits for its own answer still ends the user's call with "unexpected message". That is SESS-03, with the direct and room crossings.
- **Not started:** ids in the Flutter API (CALL-04). An old `CallEnded` can still reach a call the user has just started, because Dart sets its state before it calls the core.
- **Left on disk:** `rust/target-wasm` in the worktree and the `mirror*` directories under `proto-calls/`, which are source copies for the test runs.
- **Docs:** `CONCEPTS.md` is updated. Several files in `docs/solutions/` still name `HeldCalls`, `AcceptPromptGuard` and the parked-prompt registry.

## Is it worth doing

Yes, through step 8.

- **For it.** SESS-01, SESS-02 and CALL-01 were three symptoms of facts about one call living in several places. The incoming negotiation lost nearly a third of its lines and no longer decides who may end a call. A pending call can now be left without an owner only if its session task dies.
- **Against it.** The risk sits in step 7. My first version of it had three holes that I found by reading it again, before any test ran. A reviewer has to read `slot.rs` whole.
- **Step 8 alone saves little.** It is 28 lines of code. Its worth is that a held call without an acceptance, or a ringing one without a prompt, can no longer be written down.

**How to land it.** Steps 1 to 4 are small, and each stands alone. Step 1 fixes a live bug and is worth shipping first even if nothing else follows. Steps 5 to 8 belong in one pull request, or 5 and 6 in one and 7 and 8 in another, since step 8 rewrites most of what step 7 adds to `slot.rs`. If the work has to stop early, stop after 4 or after 7. After 6, prompts are still in their own registry and SESS-01 is still open.

## After review

The review is [review-calls.md](prototype-calls-review.md). Its 13 probes all failed on the reviewed head. I ported eight of them to the base, where seven fail too, and ran the Chrome test on both. RC-01 was a live regression of mine that would have blocked a merge, and it is fixed. RC-05a, RC-06a, RC-06c and RC-08a were smaller ones of mine, also fixed.

The stack is now 21 commits, `0001` to `0021`. The first ten have the same final tree as the reviewed ones, with the web fix moved into step 2, and every commit compiles for wasm. The reviewed patches are in `proto-calls/superseded/reviewed-470ec52c/`. Logs are in `proto-calls/logs/after-review/`.

### Findings

"Same" in the base column means the ported probe fails there on the same assertion. "Reachable" means I found a production path by reading the code. Only RC-01 was reproduced in the running app.

| Finding | Class | Base | What I did |
|---|---|---|---|
| **RC-01** late microphone stays live | **Real, my regression**, from step 8 | Chrome test passes 5 of 5. Reviewed head fails 5 of 5 | A call that is active takes no more input. Now 5 of 5. `c28f47de` |
| **RC-02a** late acceptance ends the next call on screen | Simulated only. The accept dialog is modal, and the next call would have to connect before the answer crosses from Dart to Rust | Has the same unguarded `CallEnded`, after a removed contact or a drain (by reading) | The end goes out under the lock, and only while the frontend shows no newer call. `1b41d26e` |
| **RC-02b** acceptance lost when another offer replaces the prompt, or between unlock and notice | Real and reachable, in a window of milliseconds | Loses every late acceptance, and the app stays on "Connecting" (by reading) | A replaced prompt has a notice, and it is published under the lock. Same commit |
| **RC-02c** two-second limit on a late answer | Needs a stalled frontend | Never waits | Limit removed |
| **RC-03** claim uses an old withdrawal, decline or deadline | Real and reachable, narrow | Same, for both probes | The checks moved from the idle loop into the claim, under the slot's lock. `b1cfa9cb` |
| **RC-04a** a replaced session overwrites the consent to a crossed offer | Real, very narrow | Same | That write is gone. The consent is given when the call starts, in a directory turn that takes only the current session. `7f2224b8` |
| **RC-04b** a restored predecessor starts another session's call | Simulated only. A predecessor comes back after its replacement has settled its call | Same | An accepted call starts only on the session of its acceptance. Same commit |
| **RC-04c** `Connected` from a held call | Simulated only. The controller reports it between start and settlement | Same | Needs an active call. Same commit |
| **RC-04d** a crossed offer's failure ends the user's own call | **Wrong as a defect.** `a_failed_setup_for_a_crossed_offer_ends_the_users_own_call` requires it on the base, and the review itself keeps that outcome | Same | Nothing |
| **RC-05a** answer to a reservation nobody read is stranded | **My regression** in a guarantee. No production path drops a session's future, because each runs in its own task and the drain joins it | Passes | The wait for the answer gives an unread acceptance up when it is dropped. `e2aeac24` |
| **RC-05b** a failed directory leaves a dial that the next iteration places | Needs a panic in a directory turn | Same | The directory ends pending calls when it goes away, one line. `0ed6a89f` |
| **RC-05c** opener panics | Simulated only. Both shipped openers clone a few values and spawn a task | The panic takes the session down, and the drain frees the slot (by reading) | Nothing. The probe still fails |
| **RC-05d** closed directory leaves a ringing call | **Wrong for the app.** The iteration always drains before it closes, and the drain ends the call | Not ported | The probe passes since RC-05b |
| **RC-06a** a replaced ringing call wakes no waiter | Mine. Nothing waits on a ringing call today | Kept the generation, so it cannot occur | Fixed. `4b2d1382` |
| **RC-06b** comment on the lock claims too much | Right | - | Rewritten to say what runs under the lock |
| **RC-06c** a room reports its end before its statistics have stopped | Mine, from step 4 | Reports it after the join | The slot is freed and the end reported last. `00773366` |
| **RC-07** lost assertions, helper that panics | Right | - | Helper fixed. One end per retirement, another peer's authority and the closing of a replaced prompt are asserted again. `0ae91551`, `0525ed4f` |
| **RC-08a** ringtone cloned | Real. Two copies per waiting offer, and one kept for the whole call | One copy, handed to the prompt | Moved into the prompt. `926c75af` |
| **RC-08b** public start returns no id | Real, on the base | Same | Out of scope, this is CALL-04 |

**Where I disagree with the review**

- *Effects outside the lock (RC-06).* The review wants a transition that returns its effects. The end has to be queued before another thread can take the slot, so a second ordering mechanism would replace a send that never waits. I kept the lock.
- *Semver (RC-07).* The deleted error variants are visible only to `telepathy-cli` and the app in this repository. Splitting that part out of step 2 is still a fair request for reviewers.
- *A start that meets an expired prompt (RC-03).* The timer can fire a moment late, and a start then accepts the offer. The caller waits two seconds longer than the callee, so that answer is still valid.
- *256 MiB of ringtones (RC-08).* The base keeps one ringtone per waiting offer too. The reviewed head doubled that.

The helper that panicked had hidden nothing. All directory tests passed unchanged once it stayed open.

### No attachment identity was needed

The review asks for a token with a generation per attachment. The pair of call id and session id already is one. A session runs one negotiation at a time, so the pair names at most one live attachment, and `Acceptance` and `Active` already carry the session. RC-04 made the code smaller, by 17 lines. The web microphone needs no token either. It may be staged until the call is active, whichever session opened it, and the call takes whichever arrived first.

### Lines against the base

| | Production | Net | Net code | Tests, net |
|---|---|---|---|---|
| Reviewed | +1,689 / -2,684 | -995 | -783 | -564 |
| Fixes | +250 / -177 | +73 | +43 | +164 |
| **Now** | **+1,778 / -2,700** | **-922** | **-740** | **-400** |

RC-03 (+41) and RC-05a (+30) cost the most. `slot.rs` has 1,149 production lines, from 1,090.

### Suites

All on the final head `0525ed4f`, retries off unless noted. "Steps 1 to 4" is `1399937e` plus the room fix.

| Suite | Head | Steps 1 to 4 | Base |
|---|---|---|---|
| fmt, clippy for the workspace, core and CLI | clean | not run | not run |
| wasm check of each commit | 21 of 21 | included | - |
| Main suite, with 12 CLI integration and 19 CLI unit tests | 457 passed, 2 skipped | 477 of 478. Only the SESS-02 reproduction fails, which step 6 closes | not run |
| Core integration, 3 iterations | 266, 266 and 265 of 266 | Each fails the three SESS-01 reproductions, which step 7 closes. One other failure | 255 of 256 each time, another test each time |
| Late-microphone test in Chrome, 5 runs | 5 pass | - | 5 pass |
| Whole browser suite | 12 of 12 | 12 of 12 | not run |
| `flutter analyze`, `flutter test test` against this build | clean, 581 passed, 2 skipped | not run | not run |
| System tests, privileged runner | 120 passed, 3 skipped, no reruns | not run | 120 passed, 3 skipped, no reruns |

User namespaces are blocked in this workspace, so the system tests used the privileged runner, which allows two automatic reruns. An earlier run on head needed two reruns while my own load loops were busy. One waited for a manager to start and one for WAN audio.

**Failures that are on the base too**

| Test | Base | Steps 1 to 4 | Head | Cause |
|---|---|---|---|---|
| `repeated_readiness_waits_follow_identity_changes…` | 5 of 340 under load | - | 11 of 340 under load | Shutdown can drop `Active` after readiness was reported. That code is unchanged. 0 of 400 on each side without load |
| `offer_protocol_withdraw_closes_only_the_prompt…` | 1 of 100 under load | 4 of 100 | 2 of 99 | The scripted messages arrive seconds late or never. Teardown can then stall for a minute, seen on base and head |
| `call_on_deferred_same_identity_candidate_starves…` | 0 of 40 under load | - | 0 of 40 | Not reproduced |

The differences between the columns are within chance at these counts. The first and third rows are the two failures I had left open.

Of the review's 13 probes, ten now pass. The opener panic and the borrowed dial still fail, for the reasons above. The unread reservation asserts before the hold timer has run, and my own test for it waits. Several probes needed the new signatures, and the stale crossing lost the write it simulated.

### Corrections to this report

- "The microphone's ownership compiles for wasm and is otherwise unproven" hid RC-01. The design's claim that the id is enough for the microphone is wrong.
- Correction 7 said the undo path for abandoned reservations could go. That was RC-05a.
- It also said an accepted call whose session task dies is unbounded. On native targets the failed task ends the iteration, and the drain now ends the call. The base's drain leaves an accepted call in the slot.
- "It now reports as it frees the slot", about rooms, was RC-06c.

### Tests changed since the review

- `the_users_own_call_accepts_a_crossing_offer_without_asking` expected an offer to cross after its own deadline. The idle loop already refused such an offer, and the slot now does too. A new offer still crosses.
- `an_acceptance_is_never_lost_between_a_prompt_and_its_negotiation` drops the wait instead of repeating what the negotiation did, and no longer prints which side won.
- Every other change to an existing test adds a case or follows a changed signature.

### How far to take it

**Through step 8, but in two parts, and the fixes belong inside the steps they repair.**

- **Ready to land now: steps 1 to 4** with the room fix `00773366`. This set was built and tested by itself. The SESS-01 and SESS-02 reproductions of step 0 have to wait for the steps that close them.
- **Ready for a second review: steps 5 to 8 with the fixes folded in**, as one pull request. RC-02, RC-03, RC-05a, RC-06a and RC-08 go into step 7, RC-04 into steps 5 and 8, and RC-01 into step 8. RC-05b can go with them.
- **No step has to be reverted.** Undoing step 7 would bring SESS-01 back, and the RC-03 and RC-04 gaps with it, because the base has them.

My earlier judgement was too confident about step 8. It saves 28 lines and caused the only regression a user could have hit. I still want it, because RC-04 became a deletion once each phase held its own data. The price is that every change to `slot.rs` needs the browser suite, since nothing else runs the microphone code.

The review is right that `slot.rs` is the file to audit. It is 59 lines longer than when it was reviewed. The production total is still 922 lines below the base, and all five reproductions pass.

**Still open**

- CALL-04 and SESS-03, as before.
- Windows, macOS, iOS and Android builds were not made.
- The base entries marked "by reading" were not run.
- If a platform prompt never returns, its reader task now waits for as long as the prompt does.
