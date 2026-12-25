# Direct call ownership review

**Request changes on `614213e1..470ec52c1fd4a7c92d6deddf0047821d43ee432e`.** Keep the direction, especially the audio-test lease and representing held consent in the slot. The head fails an existing browser test. Do not ship the prompt reader or weaker setup guards in this form. Several other issues below are gaps in the proposed guarantees, with no demonstrated failure in the app. Paths are relative to `rust/telepathy-core/src/internal/`. `int/` means `rust/telepathy-core/tests/core_integration_test/`.

## Who owns what

The handle owns a synchronous slot across directory iterations. One mutex protects one optional call, generation and staged wasm input. Starts and session admission go through the directory's bounded queue and oneshot replies. The start turn matches a ringing call or issues a generation-tagged permit to the current session (`directory/state.rs:584–622`). The public result still discards the ID. The idle loop consumes the permit and negotiates. User hang-up and prompt completion can run outside the directory.

`CallKind` has three exclusive uses and five direct phases. Eight public projections remain. Ringing and Accepted both project to PendingIncoming. Dialing owns the outgoing offer and optional crossed acceptance. The ringing prompt owns a listener oneshot and a watch sender. A newly spawned reader invokes the platform opener, awaits its task and races expiry and closure. The platform still gets its own Notify. Reattachment replaces the oneshot. A successful send means Accepted, a failed send means Held with a cancellation guard and a spawned expiry task. Activation transfers responsibility to a controller. The session owns port admission. Controllers tear down media before final settlement. Hang-up marks Active and frees earlier phases immediately. The audio-test and identity leases own exclusive release. Room handoff still has a separate pending guard.

The four call-specific mutexes for the slot, held call, parked prompts and outgoing offer become one. Including incoming offer history, outgoing withdrawals and prompt limits gives seven to four in that accounting. The current directory, dispatcher startup, audio registration, pending rooms and sessions also have synchronization. There is no new actor. Live ringing adds a reader task and watch plus one oneshot per attachment. The old parked reaper disappears. The held timer now cancels. The reader and its platform task can outlive a call. `finish` usually queues a terminal observation while holding the mutex, then closes web input and prompts after unlocking. Refusals, replacement and late frontend answers have separate effect paths.

The author's split of test blocks and production yields 1,689 lines added and 2,684 removed in production, 564 fewer test lines. Net diff across all 46 files is +3,265 / −4,824. The slot's production part grows from 805 to 1,090 lines. This is a real reduction in distributed state. It raises the importance of auditing each slot entry point. Estimates below give overlapping rough edit ranges based on the named methods, excluding tests.

## RC-01 · Blocker · A late browser microphone stays live

**Bug class, high confidence, reproduced in Chrome.** `8ba54ba3` drops the phase check that protected `411ebcd3`. Compare base `call/slot.rs:189–205` to head `:445–463` and `media/audio.rs:149–160,260–273`. Session A starts opening a microphone. B takes over the accepted call with the same ID, opens its own input, goes Active and consumes it. A finishes. The ID still matches and the staging cell is empty. The stale input can now sit live until teardown. The fact that B sends audio is insufficient.

`system-tests/browser/test_browser_calls.py:255–275` at head observed `['live', 'live']` where `['ended', 'live']` was required. The companion replacement-audio test passed. See browser output and run artifacts. I did not run a separate base browser build.

**Change**. Restore full-snapshot checking as the immediate fix. Make setup issue an input request keyed by call, phase and attachment before awaiting permission. Validate on install, access to staged sample rate and take. Drop rejected handles outside the lock. Preserve deliberate reuse of an already staged input across a pre-connection hold. Cover both opens pending in the same phase, both completion orders, hang-up, and the existing Chrome pair. This corrects row 15 of the design too. Estimate 15–35 removed, 35–80 added across slot, audio and setup callers. High regression risk on wasm, no protocol or FRB change.

## RC-02 · High · The prompt reader can end the next UI call or lose the accepted call

**Bug class and API shape, high confidence on queue traces.** The ordinary end ordering fixed by `3310712d` is valuable. `3dc3e051` adds a second producer of unscoped ends. At `call/slot.rs:481–515,862–902` withdrawal frees the slot, the successor connects, then the old platform task returns true. The observed queue was `[Connected, CallEnded("", true)]`. Dart's `lib/core/utils/unseen_call.dart:12–25` accepts events whenever any call is live. `lib/main.dart:202–212` clears the current call unless locally ending. This trace exercises the real slot and an observation recorder, without running Dart. It proves the queue reversal. UI reachability depends on callback timing.

The converse also fails. Let the old affirmative answer be ready but unpolled when another offer replaces the ringing owner. `:824–828` deliberately closes it with `None`. The first end count was zero. Dart enters Connecting before returning true (`lib/main.dart:120–159`), so a new prompt can also be refused while the old one appears live. Additionally `finish` unlocks before publishing the late notice. The reader can lose the race to settle, then read `None` before `prompt.close`. `refuse_prompt:967–983` has the same publication gap. Waiting two seconds then dropping the JoinHandle detaches a slow task. Shutdown's flush (`../internal.rs:408–418`) cannot order a later send from that task.

**Change**. Key prompt, acceptance decision and lifecycle events to one attempt. Commit the frontend transition only after confirmation of a still-current acceptance. Supply a distinct stale outcome. Retire the synthetic unkeyed late end. In the interim publish a closure reason atomically with removal and join or cancel readers on shutdown. This alone cannot make a delayed global end safe. Keep one ordered producer for normal ends, silence for local hang-up and unanswered calls, exactly one connected event across re-drive, and the active media cleanup barrier. Re-run `review_late_answer_*` and `review_replacement_offer_does_not_lose_*` with a real dispatcher and Dart, plus answers at expiry, after two seconds, concurrent close and shutdown. High coordinated FRB/Dart risk, no wire change. Roughly 30–70 lines removed, 80–180 added across slot, callbacks, facade and UI before generated files. Coordinate with REV-06.


## RC-03 · High · The guarded claim uses stale offer history and time

**Bug class, high confidence at the directory boundary.** `session/idle.rs:271–299` samples withdrawal, decline and deadline. `session/negotiation/incoming.rs:64–77,117–130` awaits the mailbox and may wait up to two seconds on a predecessor. A parallel session or deferred candidate can record a withdrawal (`session/bootstrap.rs:208`, `directory/mod.rs:135–137`). `directory/state.rs:498–514` checks the current session only. `call/slot.rs:782–851` allows the same offer to ring anew. `Acceptance::new:103–111` makes a withdrawal revoke transfer only. `activate:998–1014` can still connect it. Refusal removes the slot before recording decline and pause (`:967–981`). A new offer may enter that gap.

Two deterministic directory probes failed. `review_withdrawal_after_validation_*` observed PendingIncoming after a fresh session had seen the offer and the old one then withdrew it. `review_expired_offer_*` queued reservation and user start together after the original deadline. Both turns ran before the spawned timer. Start answered the expired offer instead of dialing anew. A single reservation followed by a yield was cleaned up in my control run. `run_prompt` opens before polling the timer, prioritizes a simultaneously ready answer and does not sample time in `accept_prompt`. These are controlled schedules around a real check/use gap. I did not reproduce them over a transport.

**Change**. Make claim, answer and replacement reconcile the first receipt deadline, withdrawal, decline, pause and phase at their linearization point. Use one time sample there. Serialize the short history updates with slot transitions, retaining per-peer history after release. Preserve the earliest buffered deadline and the exception for valid already-accepted transfers after ringing expires. Check again before opening a late prompt. Test at and either side of deadlines, including a queued start, declined redrive, alternate-session Withdraw and pause exhaustion. Estimate 25–60 removed, 60–120 added across history, slot, idle and directory. Medium risk to rejection behavior, no new wire fields.

## RC-04 · High · A new call ID does not protect a new attachment

**Bug class, high confidence on state transitions, medium on field exposure.** `session/negotiation/outgoing.rs:199–231` awaits the local peer ID and calls `accept_crossing` outside the directory. Session A can resume after B claimed that same crossing in the idle path. `call/slot.rs:739–754,798–801` overwrites B's acceptance. In `review_stale_crossing_*` B activates and loses its session. `settle:542–568` discards A's consent because A is not B and ends the call rather than holding it. Both crossing paths can also reset the acceptance deadline for repeated receipt of one offer. This test supplies the competing slot calls directly. A later directory activation check cannot undo the earlier write.

The prototype drops the three release roles of REV-02. `directory/state.rs:526–548` checks who is current but `slot.activate` does not check that Accepted belongs to that session. `review_restored_predecessor_*` made A current again through the room restoration API after B had taken the direct acceptance. A could activate B's attachment. This is an intentionally artificial API test. I found no normal room takeover producing that exact direct-call sequence. `review_controller_cannot_connect_*` can emit Connected from Held (`:1019`). The real controller normally calls after activation. `end:524` accepts any current ID in any phase. A caller holding an earlier phase's ID can terminate a later one. There is no demonstrated arbitrary call to it from a stale timer. The held timer also checks Held and is canceled, and repeated holds currently keep the original absolute deadline.

`IncomingClaim::Crossed` becomes plain Accepted (`incoming.rs:108–110,258–304`). `settle` can terminate Dialing for any non-loss completion, as `review_a_borrowed_*` shows. This probes a design guarantee. The base already intentionally ended the user's own call on failed crossed setup, covered by `a_failed_setup_for_a_crossed_offer_ends_the_users_own_call`. Distinguish that explicit fatal decision from surrendering a borrowed claim. Retain the existing fatal-error outcome unless product behavior changes.

**Change**. Route both crossing writes through one directory turn. Issue an attachment token covering ID, expected phase or role, peer, offer, session and monotonically changing attachment generation. Consume it for setup, activation, connected, settlement and asynchronous cleanup. Keep user hang-up keyed to the call and final removal private. Issue separate exclusive leases. Keep absolute deadlines when transferring the same answer. Require a real A→B→A stale-token test and controller tests in addition to the probes. Estimate 55–120 removed, 100–200 added across slot, directory, both negotiations and controller. High risk to glare semantics, no storage or wire change.

## RC-05 · High · Failure and cancellation can leave a call without a worker

**Bug class, high confidence in the narrow probes, limited production reachability.**

* `directory/mod.rs:98–110` sends the result of a turn even when nobody will consume it. A reservation reply can own a listener receiver. `slot.rs:930–955` treats successful send as ownership transfer. In `review_dropping_an_unread_*` I queued a reserve, waited for a later directory turn, answered by public start, then dropped the unpolled reserve reply. It stayed PendingIncoming after two offer windows. A successfully queued outcome does not prove a live negotiation. The receiver close-and-drain logic protects a worker already inside `await_answer`. I found no ordinary caller routinely aborting in this exact interval. A worker panic can still strand Accepted.
* `review_failed_directory_*` injected a failed turn after start and before permit consumption. `directory/state.rs:630–636` signals sessions and candidates. A dead directory returns an empty drain. `runtime/manager/iteration.rs:166–173,344–377` has no final cleanup for an unplaced dial. A successor sharing the handle returned `Rearm::Notified` for that start. This is evidence at the directory boundary of an inherited failure path. I did not observe spontaneous redial on a healthy iteration.
* `review_opener_panic_*` made a custom opener panic before returning its task at `slot.rs:873`. The detached reader and deadline both disappeared. Ringing persisted after two windows. The shipped openers spawn promptly. A panic inside a returned task is a different case, handled as prompt failure.
* `review_closed_directory_*` kept a live TestPrompt through the existing closure scenario. Fallback `directory/mod.rs:401–416` calls settle, which ignores Ringing. The slot stayed PendingIncoming at the assertion. This is bounded by the reader if it is healthy. A normal drain before close also abandons pending calls.

**Change**. Move an armed reservation guard in the reply. Disarm on attachment handoff or explicit refusal. On abandonment settle only the exact attachment, retaining live consent as Held if appropriate. Ensure a reader exit resolves its own ringing generation on failure. After stopping an iteration and joining its workers reconcile remaining direct calls for that iteration, leaving a running controller responsible until stopped. Exercise unread replies before and after acceptance, dropped re-drive, opener and worker failure, failed-directory restart and normal drain. Estimate 15–45 removed, 60–130 added in directory, slot and iteration. Medium risk to shutdown and retry, no FRB change.


## RC-06 · Medium · One mutex does not create one teardown or one ordering domain

**Over-engineering and bug class, high confidence.** `lock:363–367` says poisoning can only occur in a test helper because no other slot holder runs code that panics. `accept_prompt:931–955` calls `prompt.close`, sends outcomes and takes `IncomingOffers` locks while holding it. It starts a held task. Ringing spawns the reader in that mutex. `finish` invokes tracing, cancellation guards and `FrontendEvents::call_state` there. The latter takes a startup mutex, may spawn the dispatcher and sends unbounded (`frontend_events.rs:176–204`). `hang_up:669` can invoke the directory's withdrawal callback. The callback has further locks and random offer IDs. All ordinary await points sit after release of this lock, and I found no inverse lock order. The quoted safety rationale is too broad even if poisoning is not presently a user-visible issue.

The public wait at `call/slot.rs:403–409` now waits only for ID change. Ringing replacement changes ID without notifying (`:824–828`). `review_replacement_offer_wakes_*` remained pending. It depends on the timeout's later poll, so this may be bounded rather than indefinite. Its comment about newer generations still matches the implementation.

Lock unification is a good reason for the refactor. One final removal path still contains special cases for Ringing, Held, Active hang-up, exclusive kinds and the frontend. Several methods bypass it. Retaining early dispatch fixes the base history, but `room/controller.rs:635–654` now queues an end before its statistics join. Do not trade order against cleanup. Room and identity handoffs have separate ownership phases. `media/call_audio.rs:89–121,150–170` also detaches statistics. The audio-test slot lease does not establish ownership for all audio resources.

**Change**. Define a synchronous transition returning owned effects. Compute events, input closure, task cancellation and outcomes under protection, then execute effects after release. Reserve a small ordered event sequence for ends and next-call connections. Give guards call-specific cancellation. Wait for final media cleanup before the terminal event, without waiting on a foreign lock. Do not move callbacks into the directory to fix this. Keep waiters on the last relevant generation and define replacement semantics explicitly. Keep the web input closure after unlocking. Tests should cover successor event order, pending waiters, input setup, active hang-up, held expiry, cancellation and real dispatcher behavior. Estimate 35–90 removed, 70–140 added. Medium risk, no protocol change. The dispatcher should separately bound backlog or account for disconnections.

## RC-07 · Medium · Shrunken test coverage and speculative API cleanup obscure the invariant migration

**Testability and API shape, high confidence.** Most removals are mechanical unwrap cleanup or migrations to the consolidated APIs. The real assertion changes need auditing.

| Base location | Head coverage | Residual gap |
|---|---|---|
| Old slot `852–981`, acquire, release, wrong peer, non-direct | `slot/tests.rs:208–290,291–331` plus prompt and held tests | Release matched full snapshot. ID and phase only cover some authority. Borrowed offers and full wasm snapshot are not covered. |
| `988–1118`, matches and ownership acquisition | The start/offer matrix above | The wrong-peer case became a row. Active versus idle distinctions changed with the representation. |
| `1253`, concurrent ownership loss | New stale-ID matrix and acceptance race | The old test took a barrier sequentially and then waited. No lost concurrency test should be claimed. |
| `1379,1399,1435`, snapshot results, wrong-peer and failed acquisition | Matrix, acceptance carry and directory transfer | Borrowed-release and failed-acquisition authority assertions disappear. The wrong-peer carry check needs a focused counterpart. |
| `1453–1869`, stale phase, replacements, atomic snapshot, direct and exclusive teardown | `nothing_issued...`, `an_acceptance_ends...`, `a_hang_up...` and leases | Old stale-phase snapshot release is not equivalent to generic stale-ID release. Old `1505` covered acquired, matched and wrong-peer rows. New coverage splits these and adds methods without the same authority proof. |
| Old held `172–238` | `a_held_call_resolves_once...`, `a_late_hang_up...` and `a_hang_up_wins...` | The expiry now observes just the slot and end count. The late race is reduced to 1,000 rounds of Active→Accepted. The new tests no longer prove dispatched end ordering. |
| Old prompts `318–440` | `a_prompt_without_a_session...` and `an_open_prompt_moves...` | Successful same-offer transfer preserves closure. `park_replacing_previous_*` cancellation lacks the same direct assertion. Remove the intentionally invalid None-generation case. |
| Old prompts `519,540` | Withdraw and replacement integration tests | Keep offer identity and declined history in focused tests rather than only event timing. |
| Directory state | Most tests retain names and are ported | `a_replaced_session_cannot_activate` is outgoing only. `retirement_waits..._once` loses its exact-once signal assertion. It checks only the slot. |
| Directory tests | Reuses `incoming` | `directory/tests.rs:32–42` drops TestPrompt immediately. Its spawned task panics at `slot/tests.rs:75–79`, and settle ignores Ringing. `review_closed_directory_*` fails when the prompt stays live. |
| Integration migration | Existing lifecycles retain most names and assertions. Six new CALL-01 tests are useful | `offers_withdrawn_at_wire_speed` now allows fewer opened prompts while logging still reports exactly three in the author's run. SESS-01 timing helper follows state changes. The crossed fatal setup invariant remains. |

The 32 old call-slot tests really became five general tests, supplemented by prompt and held coverage. Three old held tests are represented again. Seven old prompt cases are intentionally changed, subsumed or invalid. Integration sources migrate dozens of call sites without substantive behavior changes except those cited above. This needs a deliberately maintained test mapping, not an equivalence claim based on test names.

`1dd73905` also deletes eight unused public `ErrorKind` variants, five conversions and snapshot poisoning errors. `pub mod internal` exposes them outside the FRB surface, so this is semver-visible Rust API cleanup beyond the stated goal. Its mechanical migrations are safe to retain if the compatibility change is intentional. Split it from behavioral work or declare it in the PR. Keep the audio-test lease and phase-specific constructors. Add failing negative tests for each newly asserted authority rule.

**Change**. Port the assertions first, test current public transitions with real dispatch and mocked platform timing, then remove duplicated registries. Keep or remove error variants independently. No lines removed in the correction work. Expect 60–150 lines of focused tests, moderate initial implementation overhead and low wire risk. Generated bindings do not need changing for these internal signature edits.


## RC-08 · Medium · Ringtone ownership regresses and the proposed API still discards call identity

**API shape and over-engineering, high confidence statically.** `session/negotiation/incoming.rs:65–77` clones `other_ringtone` into every opener closure. The prior implementation consumed it via `take`. Each bounded turn may now retain up to `MAX_RINGTONE_LENGTH` = 4 MiB (`../internal.rs:82`). Sixty-four pending attempts could retain roughly 256 MiB before stale task retention. A large legitimate remote ringtone is not constant. Capture ownership once in a real, bounded prompt resource or move the payload into the one attempt allowed to consume it. Reject claims before cloning. This adds roughly 5–20 implementation lines and 10–20 test lines. Low protocol risk.

The public start returns bare success through `directory/state.rs:72–78` and `../internal.rs:293–322`. `end_call:324–353` snapshots the current owner and acts on that ID without an attempt passed by the user. Normal under-lock state observation and one emitter are important. They cannot solve CALL-04 or let Dart verify a completion. A synthetic terminal event cannot establish attribution either.

**Change**. Do not adopt `CallStart::Started(CallId)` by itself as an attempted API solution. A start result needs a lifecycle token that is carried by calls, accepted prompts, chat and video as REV-06 specifies. A synchronized owner command can internally select the current attempt while the external API migrates. Each command and call lifecycle effect needs that token through dispatch and Dart. No ID collision or external ordering repair by sleeps. Preserve acceptance-before-connect and ordinary active hang-up. This larger coordinated change is out of scope for merging steps 1–6. Its likely size is hundreds of lines across Rust, generated bridge code and Dart. High FRB risk, no wire change.

## PR verdict and smaller landing units

**Do not merge the ten-commit stack as a whole.** I approve the ownership direction after the blockers and high findings are corrected. The stack reduces duplicated state and attacks recorded races. Browser evidence now contradicts the report's completion condition.

| Range | Verdict and next action |
|---|---|
| `b2fdd930`, orphaned ringing deadline | Keep as a targeted fix. It explicitly retains the prompt registries and `PendingDirectCallSlot`, so it is a credible independent fix. Add full-prompt close, alternative-session withdrawal and unread-start tests. Apply only this change in a fresh worktree and run call integration plus the browser pair before assigning a PR. |
| `1dd73905`, infallible slot and error removal | Split public error cleanup from slot behavior. Preserve caller-derived peer checking. Fix the wasm `?` before intermediate commits rather than accepting broken intermediate targets. |
| `faa3191b`, audio-test lease | Keep and ship with focused lifecycle tests. Do not imply that it owns detached audio statistics. |
| `3310712d`, one end path | Keep final removal after active media stops and the under-lock event ordering. Reject generic authority by ID and the report's lock-safety argument. |
| `b10aaf87`, carry the ID | Useful only with typed phase and attachment authority. Test A→B→A and stale web setup alongside every new caller. |
| `3ce80b6d`, Held phase | Keep the representation, first deadline and cancelable timer. Fix crossing deadline renewal and closure tests before merging. |
| `3dc3e051`, ring reader | Request changes. Implement outcome ownership, reservation abandonment and cleanup before relying on the saved registry lines. |
| `8ba54ba3`, typed phases | Keep phase-specific invariants. Restore full setup snapshots before this stack can pass the browser suite. Do not treat the net reduction as validation. |
| `470ec52c`, prompt integration tests | Keep many scenarios. Add real prompt lifetimes, one exact-once event check and explicit closure assertions. |

The estimate for retaining steps 1–4 with their tests is approximately 500–700 gross production edits across slot, directory, prompt and session code. Splitting public Error variants adds about 62 changed lines. Stopping after step 4 remains a coherent smaller improvement. Consolidation beyond it is a second review.

## Considered and rejected

* **One mutex for the whole subsystem.** Rejected. Prompt limits, peer offer history and current directory state outlive individual calls. Task and transport resources need different lifetimes.
* **Move the frontend callback into the slot.** Rejected. It creates lock reentrancy and blocking risk. Enqueue under the chosen ordering policy and dispatch outside.
* **Remove all prompt continuation.** Rejected. CALL-01 needs an answer and expiry independent of the session currently listening. Moving the reader into the directory only hides the task.
* **Delete cancellation and always await two seconds.** Rejected. That bounds the reader without bounding its platform task. Cancellation, stale-task quarantine and explicit shutdown are all needed.
* **Count the 32 old slot tests as 32 regressions.** Rejected. Many become table rows or phase-specific tests, and the old concurrency test serialized its own threads. Test behavior and evidence, not function count.
* **Split every commit into a PR.** Rejected. The large steps rewrite one another. Landing 1–4 and then a corrected consolidated phase change gives useful boundaries without churn.
* **Change the public slot enum or add IDs throughout Dart in this prototype.** Rejected. Keep the existing eight projections through consolidation. Coordinate the frontend contract separately.
* **Reject all ends emitted while holding the slot mutex.** Rejected. The base required successor ordering, and an unbounded dispatcher send can implement it. Browser input closure and other effects still belong outside. Prefer a protected event sequence as the next simplification.
* **Use the review probes as app reproduction rates.** Rejected. They are deliberately scheduled unit tests. No frequency claim follows. RC-01 alone is a real browser run at head.
* **Conclude the canceled start test covers all reservation abandonment.** Rejected. A start uses an idempotent session permit, while a ringing claim transfers a listener and launches an independent task.

## Cross-subsystem observations

SESS-03 remains open. `session/controller/mod.rs:443–452` accepts some matching withdrawals only in the active controller. The idle withdrawal ignores the Dialing owner's own offer. A crossing withdrawal while the caller still waits for its own answer can still terminate with an unexpected-message reason. Do not fix it incidentally in this stack. Direct and room intent also remain distinct in `session/negotiation/outgoing.rs:199–249`.

The directory-panic and startup-cleanup gaps are inherited. The slot persisting across runtime iterations makes them consequential here. Reconcile workers and the slot together before adopting a durable generation. Room guards, audio statistics and the frontend dispatcher still need the owner identities assigned by their subsystem reviews. Documentation still references deleted `HeldCalls`, `AcceptPromptGuard` and the parked registry.

## Good designs worth copying elsewhere

* `CallSlotLease:1035–1063` gives construction-time ownership and exact release on drop, including identity switching and the audio-test race.
* `Phase::Held` includes consent, deadline, cancellation and terminal notice, so a hold timer cannot resume a future ID.
* Directory admission and start remain synchronous short turns. No network await or frontend callback runs inside them.
* The session stop token and controller cleanup retain useful responsibilities. The slot records the call without trying to become the session or controller.
* The assertion that a successor's Connected follows the old terminal event is a strong regression test. Preserve it with a real dispatcher as well as the recorder.
* Typed phases put an active session ID beside a running controller and prevent meaningless combinations such as Ringing without an offer. That is the right target.

## Evidence and scope

I ran `devbox-disk check` before builds, CodeGraph exploration and final sync, formatted and ran `cargo clippy --manifest-path rust/Cargo.toml -p telepathy_core` in the throwaway worktree. Clippy passed, see log. I applied only test files in that worktree. Slot patch and directory patch add 13 negative tests. They all failed on head. `cargo nextest ... --lib --no-fail-fast --retries 0 review_` reported 0 passed, 13 failed, 233 skipped, see raw output. Failures are intentional review reproducers. One browser test failed and one passed in 47.23 seconds, 10 deselected. The Rust library and wasm build had succeeded before those probes. Browser setup produced untracked `rust/target-wasm/` only in the throwaway worktree.

The two audited worktrees remained read-only. No commits or pushes were made. I did not run the complete Rust, browser, Flutter or privileged system suites and did not build other mobile or desktop targets. I did not run a base comparison browser suite. I inspected the entire changed production files, both deleted production files at base, all integration diffs and supporting small test-file diffs and the new slot and directory unit tests. Small supporting test files and integration fixtures are full diff reads rather than full-file reads. This is the only exception to the brief's full-file reading rule. The coverage table records that distinction. Dart, wasm setup and the browser test were traced beyond the changed-file set for these findings. Affected-test names and old line anchors are in the test map.

## Coverage


| File | Base | Head | Read |
|---|---:|---:|---|
| `docs/CONCEPTS.md` | 169 | 169 | Diff |
| `rust/telepathy-core/src/internal.rs` | 739 | 704 | Yes |
| `call/controller/mod.rs` | 610 | 567 | Yes |
| `call/controller/tests.rs` | 482 | 483 | Diff |
| `call/port.rs` | 203 | 194 | Yes |
| `call/slot.rs` | 1907 | 1092 | Yes |
| `call/slot/tests.rs` | 0 | 865 | Yes |
| `directory/continuity.rs` | 306 | 268 | Yes |
| `directory/held_call.rs` | 285 | 0 | Yes |
| `directory/mod.rs` | 732 | 583 | Yes |
| `directory/prompts.rs` | 555 | 0 | Yes |
| `directory/state.rs` | 1603 | 1418 | Yes |
| `directory/tests.rs` | 393 | 394 | Yes |
| `error.rs` | 660 | 600 | Yes |
| `frontend_events.rs` | 497 | 513 | Yes |
| `media/audio.rs` | 506 | 505 | Yes |
| `media/call_audio.rs` | 182 | 182 | Yes |
| `room/controller.rs` | 702 | 699 | Yes |
| `room/join.rs` | 284 | 285 | Yes |
| `room/mod.rs` | 109 | 109 | Yes |
| `room/registry.rs` | 729 | 720 | Yes |
| `runtime/intent.rs` | 1010 | 977 | Yes |
| `runtime/manager/iteration.rs` | 384 | 378 | Yes |
| `session/bootstrap.rs` | 484 | 478 | Yes |
| `session/idle.rs` | 508 | 465 | Yes |
| `session/mod.rs` | 548 | 519 | Yes |
| `session/negotiation/incoming.rs` | 653 | 450 | Yes |
| `session/negotiation/mod.rs` | 186 | 176 | Yes |
| `session/negotiation/outgoing.rs` | 583 | 597 | Yes |
| `video/call/tests.rs` | 686 | 682 | Diff |
| `int/call/accepted_offers.rs` | 1147 | 1249 | Diff |
| `int/call/end_messages.rs` | 416 | 393 | Diff |
| `int/call/lifecycle.rs` | 3681 | 3589 | Diff |
| `int/call/negotiation_races.rs` | 804 | 800 | Diff |
| `int/call/offer_protocol.rs` | 1557 | 1689 | Diff |
| `int/call/public_start.rs` | 768 | 764 | Diff |
| `int/chat.rs` | 895 | 891 | Diff |
| `int/common.rs` | 2401 | 2381 | Diff |
| `int/contact_removal.rs` | 365 | 361 | Diff |
| `int/frontend/parked_callbacks.rs` | 766 | 756 | Diff |
| `int/media/audio_streams.rs` | 785 | 818 | Diff |
| `int/room/join_races.rs` | 845 | 832 | Diff |
| `int/room/lifecycle.rs` | 4132 | 4116 | Diff |
| `int/runtime/start_and_restart.rs` | 194 | 194 | Diff |
| `int/session/lifecycle.rs` | 1281 | 1268 | Diff |
| `int/session/stalled_peer.rs` | 600 | 600 | Diff |
