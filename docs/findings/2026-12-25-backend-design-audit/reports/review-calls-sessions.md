# Verification of call.md and session.md

Reviewer: independent (GLM 5.4). Source read at `614213e1` in
`/home/coder/workspaces/telepathy-worktrees/backend-design-audit`, read-only. Paths are relative to
`rust/telepathy-core/src/internal/` unless they start with `../internal.rs` or `lib/`.

## Method and limits

- Every cited line in both reports was opened. Where a report cited a range, I read the whole
  function around it. Files read in full: `call/slot.rs` (production), `call/controller/mod.rs`,
  `call/port.rs` (production), `directory/{held_call,prompts,continuity,state,mod}.rs` (production),
  `session/{bootstrap,idle,mod,negotiation/mod,negotiation/incoming,negotiation/outgoing}.rs`,
  `../internal.rs:225-580`, `media/controls.rs`, `media/audio.rs:50-300`, `runtime/mod.rs`,
  `runtime/manager/iteration.rs:300-384`, `runtime/intent.rs:540-600`, `room/registry.rs` (cited
  parts), `flutter.rs:360-385`, `flutter/callbacks.rs:30-60`, `error.rs` (cited parts), the Dart
  files cited, `docs/CONCEPTS.md`, both plans, and 24 solution documents under
  `docs/solutions/runtime-errors/`.
- Read the scratch reproduction (`scratch-call/orphan_tests.rs`, `orphan-run-3.txt`) and traced the
  log against the code.
- Not run: any build, test, wasm or platform check. The audited worktree is read-only for me and
  the brief forbids building in it. Where a report's claim depends on a build (CALL-06, CALL-08),
  I checked it by search and say so.
- CodeGraph was not used; callers were traced with `rg` and by reading.

## Verdict table

| Finding | Lines support the claim | Verdict | Smaller or changed version |
|---|---|---|---|
| CALL-01 orphaned ringing slot | yes, all | **confirmed with changes** | arm the timer in `reserve_incoming`, key `end_unanswered` by generation, keep the pause record with the timer |
| CALL-02 six stores, one call | yes, all | **confirmed with changes** | merge SESS-02 and SESS-08 in; keep the port on the session; emit after the lock; size is -400..-550 / +300..+420 |
| CALL-03 eleven end sites | yes, all 11 | **confirmed with changes** | emit after the lock inside the method; keep the notice as text; skip the `HandshakeDispatch` merge; removal overstated about 2x |
| CALL-04 no call identity | yes | **confirmed** | `end_call(Option<CallId>)`, `None` means current |
| CALL-05 event queue waits | yes | **step 1 confirmed, contradicts a documented decision; step 2 overstated** | fix the module doc; do step 1 only after a Dart re-entrancy audit |
| CALL-06 dead variants, poison | yes (by search) | **confirmed**, build not re-run | the infallible slot alone is the useful half |
| CALL-07 audio test registration | yes | **confirmed** | drop guard after acquisition only, no timing change |
| CALL-08 facade mirrors | partly | **confirmed in part**, `native.rs` has 35 `pub fn`, not 33 | not re-verified further |
| CALL-09 chat size check | cited region only | **not line-checked**, nothing found against it | |
| CALL-10 slot tests | yes, 37 test fns, not 35 | **confirmed**, depends on CALL-02 | |
| SESS-01 parked prompt has no reader | yes, all | **confirmed** | fold into the call owner: `Ringing` owns the prompt; the keyed Dart API is separate |
| SESS-02 held call and slot split | yes, all | **confirmed**, window is microseconds | merge into CALL-02 as the `Held` phase |
| SESS-03 crossed offers | yes, all | **confirmed**, with a UX consequence the report does not name | |
| SESS-04 deferred frames skipped | yes | **confirmed** | independent of the call owner |
| SESS-05 candidate ownership | `try_install` always `Some` | **confirmed** | |
| SESS-06 monitor outlives session | yes | **confirmed** by reading | outside the call owner |
| SESS-07 replacement poll | yes, arithmetic checks | **confirmed** | |
| SESS-08 unqualified acquisition | yes, all | **confirmed** | merge into CALL-02 as the authority enum |
| SESS-09 keepalive ends a room leg | yes | **confirmed** by reading, frequency unknown | outside the call owner |

No finding is wrong. Two are overstated on size (CALL-03, CALL-08), one step contradicts the fix
plan's recorded decision (CALL-05 step 2), and three need a change to be implementable as written
(CALL-01, CALL-02, SESS-01). Details follow.

## CALL-01: a ringing slot does not know which offer it rings for

**Lines.** `slot.rs:736` `try_acquire_incoming(call_slot, peer)` takes no offer. `slot.rs:71-96`
`CallSlotInner` learns the offer only in `accept` (line 378). `state.rs:687-700` `release_pending`
keeps the slot for a `Replaced` session. `bootstrap.rs:120-122` marks `replaced_by_outbound` only
for a client connection. `prompts.rs:131-150` `AcceptPromptGuard::drop` cancels unless that flag is
set. `idle.rs:344-355` and `directory/mod.rs:167-170` handle `Withdraw` on held calls and parked
prompts only. `incoming.rs:282-305` and `361-380` release by hand after `release_pending`; `:411-429`
(decline), `:306-328` (expiry) and `:394-409` (crash) do not. All support the claim.

**Reproduction.** The log in `orphan-run-3.txt` matches the code path exactly:
`session_collision_kept_new ... connection.side.client=false` (the peer's dial won the tie-break),
then `session_stopped_during_accept_prompt` on the old session, then `Withdraw` read on the new one,
then 20 s of `session_waiting_for_event`, then `slot=PendingIncoming prompts=1 ends=0
start_call=Ok(()) offer_sent=None`. The `start_call=Ok(())` with no offer has a second cause the
report does not name: `start_call_requested(Dial)` at `session/mod.rs:337` honours a permit only
while the slot is `PendingOutgoing`, so a start that matches the orphaned `PendingIncoming`
(`state.rs:802-810`) returns `Started` and the session discards the permit at `:346-350`.

**Break attempts.**
- *Is the scripted ordering one a real app produces?* Yes. A real caller that hung up during a
  glare records the withdrawal (`../internal.rs:337-340`) and its replacement session sends
  `Withdraw` first thing (`idle.rs:117-122`). A manager restart on the caller side loses that record
  (it lives in the old directory), but the orphan is the same because our session is still replaced
  inbound. The report says so.
- *Timer on wasm.* The proposal's "one timer per ringing call" is the pattern `prompts.rs:195-212`
  and `held_call.rs:68-71` already use (`spawn_task(sleep_until)` with `wasmtimer`), so wasm is fine.
- *Timer against the negotiation's own expiry arm.* `incoming.rs:306-328` and the new timer both
  end the call. The race is benign only if both go through `end_unanswered` and the release is
  idempotent. It is, but the negotiation's arm also records `prompts().declined(peer)` and sends
  `Reject(Unanswered)`; the timer must record the pause too, or an orphaned expiry stops counting
  for the Prompt Pause, which CONCEPTS says it must. That couples the slot to `PromptLimits`, which
  lives in the registry, not the slot. The report says "an expiry still counts" without saying how.
- *Stale timer.* `end_unanswered(peer)` matches on peer and state, not generation. A timer that
  wakes late, after the orphan was released and the same peer's next offer took the slot, would end
  that new call. The report says "keyed by generation" but the method it names has no generation
  parameter. The parked-prompt reaper avoids this with an id check (`prompts.rs:199-206`).
- *Step 4 removes the registry's reaper.* The reaper does two things: releases the slot and cancels
  the prompt handle. If the slot owns the deadline, something still has to cancel a parked prompt
  at that deadline, and the slot does not hold the handle. Either the timer is armed where the
  registry is reachable, or the handle moves into the slot (the CALL-02 design). As written, step 4
  leaves the parked prompt open after the slot is freed.
- *Step 3, `withdraw_incoming` ends a ringing call.* Safe at the three callers (`idle.rs:348`,
  `bootstrap.rs:208`, `controller/mod.rs:488`) because `is_unanswered()` is false once the call is
  accepted or active. The hand-coded release at `incoming.rs:361-380` becomes redundant and can go.

**Recount.** Two fields on `CallSlotInner` (+8), `reserve_incoming` passes offer and deadline (+4),
one timer (+20 to +30 with the pause record and prompt cancel), `end_unanswered` takes a generation
(+5), `withdraw_incoming` (+5), remove the registry's reaper (-18), remove `generation` from
`PendingAcceptTransfer` and `AcceptPromptGuard` and `close(slot)` (-15), simplify `take_valid`
(-8), remove the two hand-coded releases (-8). Net +45 to +60, -50 to -65. The report's range holds.

**Verdict: confirmed with changes.** (1) Arm the timer inside `reserve_incoming`, the directory
turn that already has the slot and the prompt registry, as `HeldCalls::hold` does today. One expiry
then ends the call by generation, cancels the prompt and records the pause. (2) `end_unanswered`
takes the generation. (3) Keep step 3. (4) Remove the registry's reaper only after (1), and move
the prompt handle into the slot only with CALL-02. Add the scratch test and a decline-then-replace
and expiry-then-replace case.

## CALL-02: one call's facts are spread over six stores

**Lines.** The table of copies is right: `slot.rs:81-96` (`generation`, `Acceptance.generation`,
`hung_up`, `connected`), `continuity.rs:20-24` `OutgoingOffer.generation`, `session/mod.rs:139`
`start_call_generation`, `held_call.rs:25` `HeldCall.owner`, `session/mod.rs:156-158` port keyed by
owner, `prompts.rs:36` parked prompt's `generation`. `slot.rs:813-837` test-only `try_acquire` gives
a room a peer. Three `Notify` loops at `slot.rs:523`, `:568`, `:591`. `port.rs:146-152` reads the
slot then takes a directory turn. `state.rs:813-816` is the impossible `(_, None)` arm. All support
the claim.

**Break attempts.**
- *Actor plan.* "Preserve one synchronous `CallSlot` ... An acquisition returns its exact owner in
  the same critical section" (Target ownership). A `Calls` owner returning a `CallId` satisfies it.
  "Put the slot inside the directory task" is rejected by the plan and by the report alike; rooms,
  the audio test and the identity switch need the slot without a live iteration. Not contradicted.
- *CONCEPTS.* It names the eight slot states and the generation rule. The phase enum is a rename
  with finer direct phases; the glossary must change with it ("direct edits are fine").
- *`acceptance-outlives-its-call` pitfall.* "Retiring the acceptance when the call becomes active
  breaks real calls": a caller re-drives an offer whose call is active on a session being replaced.
  The proposed `Active { acceptance: Option<Acceptance> }` keeps it. Good.
- *Tests.* 129 `CallSlotState::` uses in 17 integration test files and 82 in `src` outside the slot.
  A projection `Dialing→PendingOutgoing`, `Ringing|Accepted→PendingIncoming`, `Active→ActiveDirect`,
  `Held→AwaitingRedrive` keeps them without changing what they assert.
- *Release authority.* `release_if_session_absent` is true exactly for an owned incoming slot
  (`slot.rs:736-786`), and the crossed incoming case carries no snapshot at all (`:750-755`). The
  report does not replace that; SESS-08 does (incoming owner, outgoing owner, borrowed crossed).
  Without it, `Calls::end(id)` lets a stale negotiation end its successor's call, which is the
  `stale-accepted-negotiation-abort-goodbye-livelock` rule in its other half. The two proposals
  must merge.
- *Port inside the lock.* `SessionState::call_port` returns `None` as soon as `stop_session` is
  cancelled (`session/mod.rs:214-224`), before the controller's teardown closes it. With the port in
  `Calls`, a chat sent in that window is accepted and dropped instead of refused. Harmless, but it
  is a behaviour change, and `mpsc::Sender`s would live under the one global call lock. Keep the
  port on the session, keyed by `CallId`.
- *Emitting under the lock.* `Calls::end` emits a non-blocking send, which is safe under a std
  mutex on native and wasm. But `return_to_idle` drops the web input after the lock "because closing
  calls into the browser" (`slot.rs:237-246`), and the directory's own rule is "return effects and
  emit outside the lock" (SESS-02). Emit inside the method, after the lock. Nothing for the caller
  to do, which is CALL-03's requirement.
- *Held timer.* `HeldCalls::hold` spawns `sleep_until(until)` keyed by generation. The same timer
  keyed by `CallId` works; cancellation is unnecessary, the generation check suffices today.

**Recount.** `slot.rs` production is 805 lines, `held_call.rs` 158, `OutgoingOffers` about 70,
`port.rs` lookup about 8: about 1,040 at most. But about 200 lines of `slot.rs` survive in some form
(the web input, the `Notify`, the doc comments on each rule), and `hang_up_requested` plus the two
wait loops become one `wait_until(predicate)`. Realistic: -400 to -550, +300 to +420. The report's
-350..-500 / +250..+350 is a little optimistic. "The gain is fewer states more than fewer lines"
is right.

**Verdict: confirmed with changes.** Merge SESS-02 (the `Held` phase, one lock for hold, resume,
withdraw and hang-up) and SESS-08 (the authority enum). Keep the port on the session keyed by
`CallId`. Emit after the lock inside the method. Do CALL-01 and CALL-03 first; they are steps
toward it. The exact type is in `call-owner-design.md`.

## CALL-03: eleven places report the end of a call

**Lines.** `grep CallState::CallEnded` in `src` finds exactly the 11 production sites the report
lists (`controller/mod.rs:224`, `held_call.rs:142`, `idle.rs:222`, `bootstrap.rs:424`,
`incoming.rs:455, 482, 513`, `outgoing.rs:348`, `../internal.rs:484`, `iteration.rs:360`,
`room/controller.rs:112`). `end` returns a `bool` (`slot.rs:666-671`); it is dropped with `?` at
`incoming.rs:298`, `:378` and `directory/mod.rs:600`. The controller uses `release_if_match` plus
`is_hung_up` (`controller/mod.rs:198-225`). `incoming.rs:448-457` reports a call it did not
release. All support the claim.

**The two-lock window is real.** `end` calls `release_if_match` (lock, release) then `is_hung_up`
(lock again). Between them a new call can acquire the slot and the user can hang up on it, which
sets `hung_up = Some(new_gen)`; `is_hung_up(old)` then reads false and the old call reports an end
the user caused. Microseconds wide, but the mechanism is exactly as described.

**Break attempts.**
- *Terminal state after teardown.* `Calls::end` emits at once, so the controller must still call it
  last, after video and audio join (`controller/mod.rs:342-346`). The report says so.
- *`EndReason` rendering.* The five `peer_*_message` helpers take the contact's nickname, which
  the owner does not have. Keep the notice as the rendered `(String, bool)` the caller computes and
  put only the silence rule inside `end`: hung up is silent, unanswered ringing is silent, anything
  else is one event.
- *`accept` on a call that is over emits the end.* `session_stopped_notice()` is a constant, so the
  owner can render it. This removes the `incoming.rs:448-457` exception. Good.
- *Merging `HandshakeDispatch` into `CallEnd`.* `CallEnding` (`controller/mod.rs:541-572`) already
  is `CallEnd { notice, close }`. `HandshakeDispatch` exists because `perform_call_handshake_dispatch`
  is shared by both negotiations; collapsing it saves about 15 lines and touches both. Low value,
  skip it.

**Recount.** Eleven sites of three to five lines become one each (-35). `end`, `release_if_match`,
`is_hung_up`, `end_unanswered` become two methods (-20). `incoming.rs:448-457` (-10). The outcome
types stay. Realistic: -80 to -130, +50 to +90. The report's -150..-230 is about twice what is
there.

**Verdict: confirmed with changes.** Emit after the lock inside the method; the notice stays
pre-rendered text; skip the `HandshakeDispatch` merge; size overstated.

## CALL-04: `end_call` and call events do not say which call they mean

**Lines.** `../internal.rs:310-317` snapshots whatever is current. `audio_settings.dart:277` uses
`endCall()` to stop the test. `state_controller.dart` has 26 uses of the attempt counter and its
checks. `main.dart:180` reads `currentCallAttempt` when `Connected` arrives. `unseen_call.dart:12-25`
ends a call that connects while the app shows none. All support the claim.

**Break attempts.**
- *The race.* Peer hangs up, the user presses the button, the slot frees, another contact's offer
  takes it, the late `end_call` snapshots `PendingIncoming` for the other peer and `hang_up` fires
  the prompt's `hang_up_requested` arm (`incoming.rs:282-305`), which declines and starts a pause.
  The window is one Dart round trip. Real.
- *Fix plan phase 2.* "The UI already calls `endCall()` after `cancelCurrentStartOperation()`
  (`contact_widget.dart:311`)". A start cancelled before its turn never gets an id, so the no-id
  form must keep working. `end_call(Option<CallId>)`, `None` meaning the current call, is the
  smallest shape that keeps that call site correct.
- *FRB.* `CallState` gains an `id` field on every variant and `start_call`/`join_room` return the
  id. Regeneration is required; the CLI protocol needs the id or the default.

**Verdict: confirmed.** Smaller version: `end_call(Option<CallId>)` with `None` meaning current;
Dart passes the id it has, and `isForUnseenCall` passes `None`.

## CALL-05: the event queue waits for answers only tests need

**Lines.** `connect.rs:183-193` emits `Connecting` and `:280-298` awaits it inside the scopes;
`endpoint.rs:41-47` awaits `Starting`. `flutter.rs:374-378` is `(void.lock().await)(args).await`,
and the guard temporary lives to the end of the statement, so the per-callback mutex is held across
the Dart future. `frontend_events.rs:62-66` claims an unanswered callback delays neither later
observations nor the emitter. Lines support the claim.

**Break attempts.**
- *The fix plan decided this.* Phase 1, "Flutter behavior": "Keep the lock, because it is what keeps
  Dart-side order. Core no longer waits on it. A flush proves invocation, not delivery." Step 1
  reverses that decision. It may still be right, but it needs the Dart re-entrancy audit the report
  lists as a risk and did not do. The module doc's sentence is the thing that is wrong: it is true
  of invocation and false of delivery, and the fix plan already says so.
- *Step 2 removes the `Connecting` wait.* The fix plan kept it on purpose: "22 `park_connecting()`
  call sites, plus the `session_connecting` system stalls, use that wait as their hold point. Keep
  that one." The actor plan's shutdown rule 4 also says "Preserve cancellable `Starting`
  acknowledgement". Step 2 contradicts both. The production benefit is small: the wait is bounded
  by how fast Dart answers `session_status`, which sets one map entry.
- *Tests.* The report counts about 21 waits in 7 test files; the plan counted 22. Both must move to
  another hold point if step 2 lands.

**Verdict: step 1 confirmed as a code-versus-doc mismatch; it contradicts the fix plan's recorded
decision and needs the Dart audit first. Step 2 overstated.** Smaller version: correct the module
doc to say "invocation, not delivery" and leave both waits.

## CALL-06: the error type has dead variants, and mutex poisoning makes the slot fallible

**Lines.** `rg ErrorKind::<v>` outside `error.rs` and the generated bindings finds the eight
variants only in `tests/call/end_messages.rs` and in `error.rs` itself; `is_session_critical`
tests `KanalReceive` (`error.rs:307-312`). `slot.rs` has 16 `Poison(` constructions and 6
`into_inner` recoveries. Supports the claim. The build claim ("compiles with `--features native`
and `--features flutter`") was not re-run.

**Verdict: confirmed** by search; the infallible slot is the half that removes the `Result` spread
(`state.rs:512-517`, `idle.rs:244-258`, `../internal.rs:313-316`).

## CALL-07: the audio test registers outside the slot

**Lines.** `controls.rs:37` `end_audio_test: StdMutex<Option<Arc<Notify>>>`, `:94-117` register
and end, `:262-279` the registration's `Drop`. `../internal.rs:321-327` combines the two in
`end_call`; `:521` and `:531` are the only production callers of the unconditional
`CallSlot::release()`. Supports the claim.

**The leak, traced.** Drop the future after `:516` and before `:531`: the registration clears on
drop, the slot stays `AudioTest` with `direct_peer = None` (`slot.rs:641-660`). `end_call` then
takes the `else` at `:354-357` ("failed to end anything"). `drain` and `stop_peer` call
`end_unanswered`, which refuses `AudioTest`. Nothing frees it short of a process restart. Confirmed.

**Break attempt.** "Take the slot at request time" changes when a waiting test blocks calls; today
it does not. The leak is fixed by a guard created after `:516` whose `Drop` calls
`release_if_match`; no timing change.

**Verdict: confirmed.** Smaller version: the guard after acquisition only.

## CALL-08: the facade holds call policy and is mirrored twice

`native.rs` has 35 `pub fn` including the two constructors, so 33 forwarded methods is right; my
first count of 19 missed the `pub async fn` form. `runner.rs:25` wraps the client in `RwLock`
because of `start_manager(&mut self)` (`native.rs:80`). `start_session(` appears 224 times in the
integration tests, against the report's "about 200". The actor plan's CLI migration rule already
covers the rewrite. **Confirmed in part**; I did not open `native.rs` beyond the signatures.

## CALL-09: the chat size check reimplements the wire encoding

`chat.rs:64-136` has the counting `BoundedSizeWriter` and `chat_message_fits_frame`. I read the
cited region only. **Not line-checked further; nothing found against it.**

## CALL-10: the slot tests repeat one assertion

`slot.rs:806-1907` is 1,101 test lines with 37 `fn` (35 tests and two helpers, close enough).
`try_acquire` and `try_transition` are test-only (`:813`, `:828`). **Confirmed**; it depends on
CALL-02 for the table to be over phases.

## SESS-01: a parked prompt has no reader for the user's answer

**Lines.** `incoming.rs:238-255` polls the handle only inside the negotiation. `prompts.rs:43-55`
`close` cancels and never polls; `:195-212` the reaper calls `close`; `:239-269` `take_valid` hands
the handle to the adopting negotiation. `flutter/callbacks.rs:36-53` awaits the Dart result.
`lib/main.dart:151-156` sets Connecting and the pending contact before returning `true`.
`../internal.rs:333-369` handles a held hang-up at once and a pending one by signal only. All
support the claim.

**The hang-up wait, traced.** `end_call` on a parked prompt: `hang_up(owner)` sets the flag; nobody
polls `hang_up_requested` (the negotiation that would is gone); `wait_for_release(owner)` returns
when the reaper frees the slot at the offer deadline, up to 10 s; `end_call` gives up at 5 s
(`END_CALL_SLOT_RELEASE_TIMEOUT`). Confirmed.

**Break attempts.**
- *"An affirmative answer while detached becomes a held call at once."* `accept_incoming` refuses
  when the relation is `Absent` (`state.rs:622-624`) and `Acceptance.session` is a `Uuid`
  (`slot.rs:70-78`). A parked acceptance needs `session: Option<Uuid>` and `can_carry_acceptance`'s
  `held != session` to accept any session when it is `None`. Representable, but the report does not
  say it.
- *A parked decline.* "Closes the offer and applies the pause immediately" sends nothing, because
  there is no session. The caller waits out its own window (12 s). The re-driven `Hello` should get
  `Reject(Declined)` at once; that needs a declined mark beside `IncomingOffers.withdrawn`
  (`continuity.rs:144-149`). The report does not say.
- *Where the answer is read.* The handle is one `JoinHandle<bool>`; it cannot be polled by the
  reaper and still be handed to the adopting negotiation. The report's "register a cancellable
  future for the answer once with the directory's existing completion set" is the right shape and
  is the same as moving the handle into the call owner's `Ringing` phase (CALL-02) with one timer
  that races the answer against the deadline. Built beside the slot it is a second owner for the
  same facts. Build it inside the owner.
- *Priority.* `incoming.rs:257-264` is `biased` so an answer ready at the same instant as the
  deadline wins. The timer's select must keep that order.

**Verdict: confirmed.** Fold it into the call owner: `Ringing` owns the prompt handle, one timer
under the owner races handle against deadline, an answer while nobody listens goes to `Held`
(callee) or records the crossed acceptance (caller), a decline while parked marks the offer so the
re-drive is refused at once. The keyed Dart API is a separate, optional change.

## SESS-02: the held call and its slot can change independently

**Lines.** `state.rs:585-608` calls `can_carry_acceptance` then `resume` then `carry_acceptance`;
`held_call.rs:54-73` locks `held` then the slot; `:77-96` the same for resume; `slot.rs:415-427`
`can_carry_acceptance` takes the slot lock three times; `directory/mod.rs:166-170` and `:680-686`
act outside any turn. All support the claim.

**The two windows, traced.** (a) `reserve_incoming`: `can_carry_acceptance` passes, `resume`
removes the held record and moves the slot to `PendingIncoming`, then `carry_acceptance` fails
because `Instant::now()` crossed `until` between the two reads. The negotiation gets
`Acquired { accepted: false }`, finds no parked prompt, and opens a new prompt for an offer the
user already accepted. (b) `hold_call` reads the acceptance (`until` still set), then
`withdraw_acceptance` sets `until = None`, then `hold` installs the record with the old `until`.
`withdraw`'s `end_if` found nothing to end a moment earlier, so the withdrawn call stays held until
the timer. Both are microseconds wide and both are real.

**Verdict: confirmed.** Merge into CALL-02 as the `Held` phase; `hold`, `resume`, `withdraw` and
`hang_up` become transitions on the one lock, and the timer is keyed by `CallId`.

## SESS-03: crossed offers bypass the normal negotiation rules

**Lines.** `outgoing.rs:206-264`: the lower-key dialer validates only the audio header, calls
`accept_incoming(..., Some(own_call))` and discards the `bool` (`:233-240`), then dispatches with
its own `args.room` and `Some(their_offer)` (`:243-251`). `:271-278` sends any other message,
`Withdraw` included, to the "unexpected message" end. `incoming.rs:40-116` and `idle.rs:287-342`
are the other two validation paths. All support the claim.

**A consequence the report does not name.** When the peer's `Hello` reaches the idle loop before
the outgoing negotiation reads it, `reserve_incoming` matches the pending outgoing slot with no
snapshot (`slot.rs:750-755`), `may_open` is true, and a prompt opens on the user's own dialing
call (`incoming.rs:196-218`). The user, who is calling that peer, is asked to accept its call.
Declining (`:411-429`) releases nothing (the outgoing side owns the slot) and the idle loop then
honours the still-pending start permit and dials anyway. The same crossing is handled by consent
in `outgoing.rs:227-241`. Which rule applies depends on which `select!` arm won.

**Verdict: confirmed.** The pure `decide_crossing` plus one executor is the right shape. Route
`Withdraw` to the matching incoming offer in every phase, then continue the local offer.

## SESS-04: deferred frames can be skipped when the call starts

`bootstrap.rs:181-291` buffers an offer and one more frame; `idle.rs:463-472` drains the buffer
first; `controller/mod.rs:440` and `room_handshake.rs:36-44` read `io.recv` raw. The accepted
path (`incoming.rs:238-255`, no prompt) never reads the buffer before the handshake. A buffered
`Goodbye` behind a re-driven `Hello` sits unread while the controller waits on the socket.
**Confirmed** by reading; the peer must keep the stream open for the stall to last. Independent of
the call owner.

## SESS-05: candidate ownership is split

`candidates.rs:57-100` `try_install` returns `Option` but every path ends in `Some(...)`; the
`None => KeptExisting` arm at `state.rs:385-391` is dead, as the report says. **Confirmed.**

## SESS-06: a session can finish while its monitor keeps publishing

`bootstrap.rs:343-347` detaches the monitor with strong clones; `:349-358` discards the outer
result. `session/mod.rs:390-447` loops on `stop_session` or `connection.close_reason()`, never on
`finished`. A replaced session is not current when it retires, so `bootstrap.rs:406-415` skips
`connection.close()`, and the monitor holds the old connection until the peer closes it.
**Confirmed** by reading; outside the call owner.

## SESS-07: a replacement wait polls the directory

`negotiation/mod.rs:109-132` polls every 10 ms; `outgoing.rs:131-132` passes the HelloAck deadline
on `SessionReplaced`, which is up to `HELLO_TIMEOUT + 2 s + 10 s = 22 s`, so about 2,200 turns.
**Confirmed.**

## SESS-08: a generation-checked start turns back into an unqualified slot acquisition

**Lines.** `state.rs:795-817` acquires in the turn; `session/mod.rs:325-352` validates the
generation and returns `()`; `idle.rs:397-412` awaits the room lookup before reserving;
`state.rs:546-564` and `slot.rs:769-785` then acquire or match either direction;
`negotiation/mod.rs:73` consumes the slot as `Some(_slot)`; `controller/mod.rs:123-145` activates
on peer and current session only; `directory/mod.rs:482-510` is the `Arc<Mutex<Option<_>>>` round
trip; `state.rs:888-893` tests reserve against idle; `room/lifecycle.rs:343, 1573, 1579` use bare
`start_call.notify_one()`. All support the claim.

**Verdict: confirmed.** Merge into CALL-02: the start turn returns `Started(CallId)`, the permit
carries the id, the crossed case carries the id without release rights, and the authority enum
replaces `release_if_session_absent` and `release_snapshot: Option`.

## SESS-09: the idle loop treats routine traffic as completion of a room leg

`idle.rs:103` creates the keepalive interval, whose first tick is immediate; `:271` is an unbiased
`select!`; `:160-163` ends a room-only session on any `Ok(true)`; `:439-443` returns `Ok(true)`
for a keepalive. **Confirmed** by reading. A room-only dialer's first iteration therefore ends the
leg without a `Hello` in roughly half the cases, unless the member's own dial carries the
handshake. Frequency in the field is unknown.

## Summary

Both reports are accurate on their evidence. Every cited line says what the report says it says,
and the scratch reproduction for CALL-01 is real: a ringing slot is orphaned when the peer's dial
wins a collision under an open prompt and the peer then withdraws, and the same hole remains for
decline, expiry and a crashed prompt on a replaced session. No finding is wrong.

What needs to change before implementation:

- CALL-01 must say where the timer lives. Arming it in `reserve_incoming` gives it the slot and
  the prompt registry in one place, so one expiry ends the call by generation, cancels the prompt
  and records the Prompt Pause. Removing the registry's reaper before that leaves parked prompts
  open. `end_unanswered` needs a generation parameter.
- CALL-02 is the right owner but lacks a model of release authority. SESS-08 supplies it, SESS-02
  supplies the `Held` phase, and SESS-01's answer reader belongs inside the same owner as the
  `Ringing` phase. Keep the call port on the session keyed by `CallId`, and emit after the lock
  inside `end`. The size is -400..-550 / +300..+420, not quite the report's range.
- CALL-03's removal is about twice what the code holds. Keep the notice as text; skip the
  `HandshakeDispatch` merge.
- CALL-05 step 1 reverses the fix plan's recorded "keep the lock" decision and needs the Dart
  audit first; step 2 contradicts the plan's deliberate hold point. The module doc is the part
  that is wrong.
- SESS-03 has a user-visible consequence it does not name: a prompt can open on the user's own
  dialing call, and declining it does not stop the dial.
- SESS-01's parked decline has no wire answer unless `IncomingOffers` gains a declined mark.

The coherent design, its transition table, the walk through every call, offer and prompt solution
document, and a step-by-step migration are in `call-owner-design.md`.
