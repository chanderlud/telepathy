# One owner for the direct call

Companion to `verify-call-session.md`. Same source and commit. This document merges CALL-01, CALL-02,
CALL-03, CALL-04 and CALL-07 with SESS-01, SESS-02 and SESS-08 into one design, and says what stays
in the directory. SESS-05 (session candidates), SESS-06, SESS-07 and SESS-09 are about sessions and
stays where they are.

## 1. Why one design

CALL-02 proposes the owner but not who may release it. SESS-02 proposes the single-lock hold,
resume, withdraw and hang-up but keeps them beside the slot. SESS-08 proposes release authority
but leaves the slot as it is. SESS-01 proposes a reader for a parked prompt as a new object beside
the slot. CALL-01 gives the slot a deadline but arms the timer where the slot cannot reach the
prompt. Built separately, they add a seventh and eighth store. Built together, one type holds
every fact about the one current call.

## 2. The type

```rust
/// Today's generation: bumped on every Idle -> non-idle transition, kept across a glare match
/// and while a call is held. A stale holder names an id that no longer owns the slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct CallId(u64);

pub(crate) struct Calls {
    inner: Arc<StdMutex<Current>>,
    /// Notified on every transition, hang-up and end.
    changed: Arc<Notify>,
    events: FrontendEvents,
}
struct Current {
    next: u64,
    call: Option<Call>,
    #[cfg(target_family = "wasm")]
    web_input: Option<WebAudioWrapper>,
}
struct Call {
    id: CallId,
    /// The user hung up this call; only its end is left, and it is silent.
    hung_up: bool,
    connected: bool,
    /// Cancels this call's timer tasks on end.
    timer: CancellationToken,
    kind: CallKind,
}
enum CallKind {
    Direct(DirectCall),
    Room,
    AudioTest { end: Arc<Notify> },
    IdentitySwitch,
}
struct DirectCall { peer: PublicKey, phase: DirectPhase }
enum DirectPhase {
    /// Our offer is out. Today's PendingOutgoing and OutgoingOffers.
    Dialing { offer: OwnOffer, incoming: Option<Incoming> },
    /// The peer's offer waits for the user. Today's PendingIncoming and the parked-prompt map.
    Ringing(Incoming),
    /// The user accepted; a negotiation is setting the call up. Today's PendingIncoming + acceptance.
    Accepted { acceptance: Acceptance },
    /// The controller runs. Today's ActiveDirect. The port stays on SessionState, keyed by CallId.
    Active { acceptance: Option<Acceptance> },
    /// An accepted call with no session, waiting for the caller's re-drive. Today's AwaitingRedrive
    /// and HeldCalls.
    Held { acceptance: Acceptance, notice: (String, bool) },
}
/// The peer's offer while it waits, riding our dial or on its own.
struct Incoming {
    offer: PeerOffer,
    answer: Option<Acceptance>,
    /// None once declined, withdrawn or expired.
    prompt: Option<Prompt>,
}
struct Prompt {
    cancel: Arc<Notify>,
    /// Set by the reader task when the platform prompt answered.
    answered: watch::Sender<Option<bool>>,
    /// The session whose negotiation awaits the answer. None while parked.
    listening: Option<Uuid>,
}
struct OwnOffer { id: u64, /// Set at the first Hello write; a re-drive reuses it.
    deadline: Option<Instant> }
struct PeerOffer { id: u64, /// Fixed at first receipt on any session of the peer.
    deadline: Instant }
struct Acceptance {
    offer: u64,
    /// The session that answers with it now. None for an acceptance given while parked.
    session: Option<Uuid>,
    /// Ten seconds from the user's answer; carrying the acceptance does not move it.
    until: Instant,
}
```

Projections keep the tests and CONCEPTS honest: `Dialing -> PendingOutgoing`,
`Ringing | Accepted -> PendingIncoming`, `Active -> ActiveDirect`, `Held -> AwaitingRedrive`.
`CallSlotSnapshot` becomes `CallId` plus a `view()` for tests. The eight slot states in CONCEPTS
become five direct phases and three non-direct kinds.

Three things in this type are new against the code:

- `Incoming` appears twice, alone as `Ringing` and riding `Dialing`. Today that is
  `PendingOutgoing` plus a prompt opened by `incoming.rs:196-218` on a matched slot with no
  snapshot (`slot.rs:750-755`). The type now says a dialing call may carry the peer's offer.
- `Acceptance.session` is optional. An acceptance given while parked (SESS-01) has no session.
- `Call.timer` cancels the reader and hold tasks on end. Today each task checks the generation
  after it wakes (`held_call.rs:70`, `prompts.rs:199-206`); that check stays as the backstop.

## 3. Where the lock lives

In `Calls`, handle-scoped, cloned into the facade, `Sessions`, `DirectCalls`, `DirectoryState`,
`RoomRegistry` and `RuntimeIntent`, exactly where `CallSlot` is cloned today. It is not a task and
not inside the directory: the actor plan requires a synchronous slot that rooms, the audio test and
the identity switch can take without a live iteration, and the directory is rebuilt on every
manager restart. Directory turns keep taking this lock synchronously (`reserve_incoming`,
`start_call`, `retire`, `stop_peer`, `drain`), as they do today.

One lock order rule replaces two: the directory never holds its own state across a `Calls` call
(it has none to hold, turns are synchronous), and `Calls` never calls into the directory. The
held-call lock (`held_call.rs:55` then `:58`) is gone, so hold and hang-up cannot miss each other.

## 4. What stays in the directory

| Stays in `DirectoryState` / `DirectoryHandle` | Why |
|---|---|
| session map, `relation`, availability, candidates, outbound generations | sessions, not calls |
| `IncomingOffers` (received, withdrawn, and a new declined mark) | per-peer history that outlives any call; a stale `Withdraw` or `Hello` on an idle session must still be recognised |
| `WithdrawnOffers` | our withdrawals that a replacement session must still send after the call is over |
| `InFlightDials` | dials, not calls |
| `PromptLimits` | per-peer pause that outlives calls |
| the `changes` watch | wakes public starts |

| Moves into `Calls` | From |
|---|---|
| `OutgoingOffers` | `continuity.rs:17-86`, becomes `Dialing.offer` (a room leg keeps a per-negotiation deadline, as today) |
| `HeldCalls` | `held_call.rs`, becomes `Held` |
| the parked-prompt map and `AcceptPromptGuard` | `prompts.rs:33-289`, becomes `Incoming.prompt` with `listening: None` |
| the audio-test registration | `controls.rs:37`, becomes `AudioTest { end }` |
| `CallSlot::release` (unconditional) | gone; its two callers (`../internal.rs:521,531`) use the `AudioTest` end |

`IncomingOffers` keeps the first-receipt deadline of every recent offer; the live one is copied
into `Ringing.offer` in the same transition that reads it. That is one fact written in two places
at one instant, by one function, which is the rule `offer-deadline-restarted` asks for.

## 5. Release authority (SESS-08)

```rust
#[derive(Clone, Copy)]
pub(crate) struct Permit { pub id: CallId, pub authority: Authority, pub session: Uuid }
pub(crate) enum Authority { IncomingOwner, OutgoingOwner, Borrowed }
```

- `IncomingOwner`: an incoming negotiation reserved or resumed the call. May end it while its
  session is `Current` or `Absent`. Today `release_if_session_absent: true`.
- `OutgoingOwner`: the start turn or `reserve_outgoing` created or matched it as `Dialing`. May end
  it only while `Current`.
- `Borrowed`: an incoming negotiation matched a `Dialing` call. May not end it; the outgoing side
  owns it. Today `release_snapshot: None`.

`DirectoryHandle::release(permit) -> Settled` is one turn:
`Released` (the call ended, the owner emitted what was due), `Retained` (the session was replaced;
the successor re-drives or adopts), or `Stale` (another call owns the id). The `Arc<Mutex<Option<_>>>`
cell at `directory/mod.rs:490-503` goes, because a `Permit` is `Copy` and nothing has to be handed
back. The start turn returns `Started(CallId)`, the session's permit (`session/mod.rs:139`) stores
the id, `start_call_requested` returns it, and `negotiation/mod.rs:73` passes it to
`call_handshake`, which activates by id and not by peer.

## 6. Timers

| Timer | Owner | Waits on | Fires |
|---|---|---|---|
| prompt reader | `Calls`, one per `Incoming` with a prompt | the platform `JoinHandle<bool>`, `offer.deadline`, `Call.timer` | answer (row 3/4) or expiry (row 7) |
| hold | `Calls`, one per `Held` | `acceptance.until`, `Call.timer` | expiry (row 11b) |
| dial deadline | the negotiation (it must write `Withdraw`) | `offer.deadline` | row 8 |

The prompt reader is SESS-01's "register a cancellable future for the answer once". It is
`biased`: a ready answer beats the deadline, as `incoming.rs:257-264` is today. A negotiation that
runs the prompt awaits `Prompt.answered.changed()` instead of polling the handle; adoption
(`take_valid`) sets `listening` and does not move the handle. On wasm the handle is
`web_task::JoinHandle`, a oneshot receiver, and polling it from a `spawn_local_task` future is what
the session task does today. A parked prompt whose platform task later answers is read by the
reader and applied by rows 3 and 4, which is the gap SESS-01 names.

## 7. The web microphone

Unchanged in substance (`web-microphone-owned-by-the-call-slot`). The input lives in `Current`.
`install(id, input)` stores it iff `current.id == id` and none is installed, else closes it after
the lock. `take(id)` hands it over iff `current.id == id`. Every `-> Idle` takes the input under
the lock and drops it after, because closing calls into the browser (`slot.rs:237-246`). Install
happens in the start turn (`Dialing` entry) or in `setup_call` (`Accepted` entry, `Room`,
`AudioTest`). Take happens in `setup_input` at `Active` entry. A call held before it connected
keeps its input for the resumed call; one held after connected has none, and the resumed call
opens a new one, as today.

## 8. Ends and events

```rust
impl Calls {
    /// Ends the call `id` if it is current. Stops its timers, cancels its prompt, releases
    /// the slot, wakes waiters, closes the web input, and emits one CallEnded when `notice`
    /// is Some and the user did not hang up. Returns whether `id` was current; nothing to act on.
    pub(crate) fn end(&self, id: CallId, notice: Option<(String, bool)>) -> bool;
    pub(crate) fn end_unanswered(&self, peer: Option<PublicKey>, id: CallId) -> bool;
}
```

The rule from `accepted-call-ends-during-collision` is inside `end`: whoever takes the call out
of `Current` reports it, once, after the release, and never after a hang-up. `None` is the
caller's statement that the frontend already knows (hang-up, start cancelled) or never knew
(ringing expiry, withdrawal before an answer). Emission happens after the lock is released, inside
the method. The controller still calls `end` last, after video and audio join. The eleven sites
in CALL-03 become eleven one-line calls; the two dropped `bool`s at `incoming.rs:298,378` and
`directory/mod.rs:600` disappear with the method they ignored.

## 9. Transition table

Marks: **I** impossible by construction, **G** ignored (logged), **E** error returned to the
caller, ★ behaviour change against today, with its source. Effects in brackets. "S" is the
session the event arrives on. Rows are events; columns are the phase of the current direct call
with that peer. A phase of a different peer: see the second table.

| Event | Idle | Dialing | Ringing | Accepted | Active | Held |
|---|---|---|---|---|---|---|
| **1. Start(peer)** in a directory turn | -> Dialing{fresh offer} [lift pause; install staged mic; notify S with id as Dial permit; Started(id)] | same peer, not hung up: G [InProgress]. other peer or hung up: E Busy | same peer: G [notify S with id as Accept permit; Started(id)] -> row 3 | same peer: G [InProgress ★ no permit stored; today latches one that is later discarded] | E Busy | E Busy |
| **2. Hello(offer)** on S, current; the idle loop already dropped withdrawn/expired offers | paused: G [Reject Declined]. else -> Ringing{offer, prompt opened, listening: S} [start reader] | lower key, yield path: -> Dialing{incoming: Some, answer: Some(acc bound to id)} [lift pause; no prompt]. idle-loop path: -> Dialing{incoming: Some, prompt: Some} (today; ★ SESS-03 decides). higher key: G | same offer: G [listening = S; the re-drive adopts] | same offer, S != session, now < until: G [session = S; no prompt]. expired: -> Ringing (asks again) | same peer: G [the negotiation waits <= 2 s for the call to change, then retries] | same offer, now < until: -> Accepted [session = S; stop the hold timer]. else: E Busy |
| **3. Answer(yes)**: prompt true or Accept permit | I | incoming.prompt: -> incoming.answer = Some(acc) [lift pause; continue our dial] | listening on S: -> Accepted{acc{session: S, until: now+10s}} [lift pause]. parked ★ SESS-01: -> Held{acc{session: None}, notice: session stopped} [start hold timer; no event] | I | I | I |
| **4. Answer(no)** | I | incoming.prompt: -> prompt None [record pause; Reject Declined for their offer; our dial continues] | listening: -> Idle [record pause; Reject Declined on S; no event]. parked ★ SESS-01: -> Idle [record pause; mark offer declined so a re-drive gets Reject Declined; no event] | I | I | I |
| **5. HangUp(id)**: end_call | I (id not current ★ CALL-04: today acts on whatever is current) | hung_up = true [record withdrawal; notify]. negotiation sends Withdraw or SessionReplaced goodbye, then end(id, None) -> Idle. S gone: the replacement's end_unplaced_calls does the same | -> Idle at once ★ (today waits up to 5 s) [cancel prompt; record pause; Reject Declined if listening, else the replacement sends it with the withdrawals ★]. no event | hung_up = true [notify]. activation refuses (row 9) -> end(id, None) -> Idle. no event | hung_up = true [notify]. controller's arm -> goodbye -> teardown -> end(id, None) -> Idle. no event | -> Idle at once [cancel hold timer]. no event |
| **6. Withdraw(offer_id)** from any session of the peer | G [IncomingOffers records it] | riding and unanswered: -> incoming None [cancel prompt; our dial continues ★ SESS-03, today "unexpected message" ends our call]. riding and accepted: answer.until = None; dial continues. not riding: G | same offer: -> Idle [cancel prompt; record withdrawn; no pause change; no event] | same offer: void the acceptance; ★ -> Idle + CallEnded("hung up", remote). today the call limps until the connection closes | same offer: controller's arm -> end(id, Some(remote hang-up)) -> Idle + CallEnded | same offer: -> Idle + CallEnded(notice). other: G |
| **7. Ringing deadline** (reader) | I | incoming.prompt: -> prompt None [record pause; Reject Unanswered if listening; dial continues] | -> Idle [cancel prompt; record pause; Reject Unanswered if listening; no event] | I | I | I |
| **8. Dialing deadline** (negotiation) | I | [send Withdraw(our offer)] -> Idle + CallEnded("did not respond", remote) | I | I | I | I |
| **9. HelloAck(our offer)** then device setup and activation | I | hung up: Reject(their offer) or Goodbye(ours), end(id, None) -> Idle. else -> Active{acceptance: incoming.answer} [open port on S; Connected once; take mic] | I | -> Active [open port; Connected once; take mic] | G | -> Active (via row 2, same offer) |
| **10. Reject or Busy(our offer)** | I | -> Idle + CallEnded(copy, remote) | I | I | I | I |
| **11a. SessionStopped(S) or SessionLost(S)**: replacement | I | G [the replacement re-arms with the same id; goodbye SessionReplaced if replaced outbound] | G [listening = None, parked ★ for an inbound replacement too; today cancels]. the re-driven Hello adopts or the Withdraw ends it | -> Held [start hold timer; no event] if now < until and not hung up, else -> Idle + CallEnded(notice) | controller's stop arm. Replaced and callee: -> Held. Replaced and caller: end(id, Some(session stopped)). known residual: the peer's Held waits out its window | G |
| **11b. SessionStopped(S)**: Absent (drain, removal) or hold expiry | I | row 13 or 14 | row 13 or 14 | -> Held if hold-able, else -> Idle + CallEnded(notice). hold timer: -> Idle + CallEnded(notice) | controller's stop arm -> end(id, Some(session stopped)) -> Idle + CallEnded | hold timer: -> Idle + CallEnded(notice) |
| **12. Candidate behind S: registered / promoted / final abort** | I | registered: G. promoted: G [re-arms]. final abort: S retires, end_unanswered -> Idle + CallEnded unless hung up | registered: G. promoted: G [buffered Hello adopts or buffered Withdraw ends it]. final abort: S retires, ends it (today's aborted_with_terminal rule) | G | G | G |
| **13. ContactRemoved(peer)** | G | -> Idle [cancel prompt and timers; clear the peer's offers; CallEnded unless hung up] | -> Idle [same; silent] | -> Idle [same; CallEnded] ★ direct, today via session teardown | -> Idle + CallEnded | -> Idle + CallEnded |
| **14. Drain** (restart, shutdown) | G | -> Idle [CallEnded unless hung up] | -> Idle [cancel prompt; silent] | -> Idle + CallEnded(notice) ★ direct | G [the controller's stop arm ends it; teardown joins it] | -> Idle + CallEnded(notice) |
| **15. Mic installed / taken (wasm)** | store iff id current and none; else close after the lock | same | same | same | take at entry | keeps its input if held before connected |

Non-direct kinds:

| Event | Room | AudioTest | IdentitySwitch |
|---|---|---|---|
| Start, Hello | E Busy | E Busy | E Busy (restart and switch: ManagerRestartDuringCall) |
| HangUp(id) | the room's own end_call; finish -> end | notify `end`, -> Idle | G (the switch owns it) |
| Drain | keep | keep | keep |

Impossible combinations the type removes: `PendingIncoming` with an acceptance whose generation
is another call's; `RoomCall` with a peer; `ActiveDirect` without one; `AwaitingRedrive` with no
held record; a held record with no `AwaitingRedrive`; a `Matched*` result with no snapshot
(`state.rs:813-816`); a start permit that names another call's generation and still fires.

## 10. The named scenarios, each one transition

| Scenario | Row |
|---|---|
| parked prompt | 11a on Ringing: `listening = None`. The reader keeps running. 2 adopts, 6 ends, 7 expires, 3/4 apply an answer with no listener |
| held call | 11a on Accepted, or 11a on Active as callee -> Held. 2 resumes, 5 hangs up, 6 withdraws, 11b expires, 13/14 end |
| crossed offer | 2 on Dialing: yield path records consent, idle-loop path opens a prompt (SESS-03 to decide). 3/4 on the riding prompt, 6 on a riding Withdraw, 9 activates with the crossed acceptance |
| hang-up | 5 on every phase; silent by `end(id, None)` |
| withdrawal | 6 on every phase; on Dialing it continues the local offer ★ |
| expiry | 7 (ringing, reader), 8 (dialing, negotiation), 11b (held) |
| session replacement | 11a: Dialing re-arms, Ringing parks, Accepted holds or ends, Active holds (callee) or ends |
| contact removal | 13 |
| manager restart | 14 (the new iteration starts with an idle `Calls` except for Room, AudioTest and IdentitySwitch) |
| web microphone | 15; closes on every `-> Idle` |

## 11. Walking `docs/solutions/runtime-errors`

Every document that concerns a call, an offer or a prompt. "Still?" asks whether the bug could
happen against the table.

| Document | Rows | Still? |
|---|---|---|
| accept-prompt-expiry-collision-leaks | 7, 11a | No. The reader is owned by the call, not the session or the registry, so a vanished caller's prompt expires whoever holds it |
| acceptance-outlives-its-call | 3, 9, 2 on Idle | No. The acceptance lives in the phase under the id and leaves with the call; a replayed offer on Idle opens a prompt |
| accepted-call-ends-during-collision | 11a, 5, 9, `end` | Mostly no: one end by the owner, activation by id and current session, hang-up silent. Residual: an active call on the caller's side of a replacement ends, and the callee's Held waits out its window. Bounded by the HelloAck hold (ordering 3) |
| terminal-call-state-before-slot-release | `end` | No, by construction: release, then emit, in one method. Holds as long as every end goes through `end` |
| stale-session-reports-replacement-call-ended | 11a, `Permit` | No. A replaced session's release is `Retained` and it cannot `end` an id it does not own |
| end-call-permit-outlives-its-call | 5 | No. `hang_up` is keyed by id and waiters ask `hang_up_requested(id)` |
| start-permit-carries-its-slot-generation | 1 | No. The permit carries the id; the consumer checks `Dialing(id)` or `pending(id)` |
| crashed-accept-prompt-leaks-pending-slot | 3/4 (Err from the reader) | No. A failed prompt is row 4 with no pause, then `end`; the reader's own expiry is the backstop |
| glare-hang-up-leaves-prompt-parked | 5 on Ringing, 6 | No. A hung-up parked prompt ends at once in the owner; the replacement sends the Withdraw first |
| glare-replacement-loses-call-offer | 8, 2 on Accepted, 9, 2 on Active | Orderings 1 to 5 unchanged in substance. Residual as above for an active call |
| stale-accepted-negotiation-abort-goodbye-livelock | 11a on Accepted, `Permit` | No. A stale negotiation's release is `Retained` and writes nothing |
| stale-call-goodbye-ends-next-outgoing-call | (SessionState) | Unchanged. `expect_crossing_goodbye` is a session fact |
| session-teardown-ends-active-call-silently | 11b on Active | No. `end(id, Some(session stopped))` after teardown |
| offer-answers-not-scoped-to-their-offer | 6, 9, 10 | Wire; unchanged |
| offer-deadline-restarted-per-session | 2, 7, 8 | No. One deadline per offer, in `IncomingOffers` and copied once into the phase; a re-drive reads it back |
| declined-contact-prompts-again-at-once | 2 (paused), 4, 7 | Unchanged in substance; `PromptLimits` stays in the directory |
| public-call-start-in-one-directory-turn | 1 | No. One turn, nothing to undo |
| web-microphone-owned-by-the-call-slot | 15, every -> Idle | No. Install and take compare the id; the input closes after the lock on every end |
| web-incoming-call-without-microphone | 9 (setup_call) | Unchanged |
| frontend-callbacks-pin-resource-owners | `end` | No. `end` emits through `FrontendEvents` after the lock, never awaited |
| peer-that-stops-reading-holds-the-call | 8 | Wire; unchanged |
| contact-removal-replaced-the-runtime | 13 | No. One peer's call ends; others untouched |
| unpublished-room-join-cancellation | Room, HangUp | Unchanged; the room's drop guard calls `end(id)` |
| chat-outside-active-call-parked, unanswered-chat-outlives-its-call | 9 (port) | Unchanged; the port stays on the session keyed by id |
| deferred-session-candidate-resolution | 12 | Unchanged in substance; the terminal obligation stays with the predecessor and ends through `end_unanswered` |
| cli-audio-test-blocks-command-loop | AudioTest, HangUp(None) | Unchanged |
| core-decides-who-may-open-a-session, manager-iteration-scope-for-dials-and-accepts | (admission) | Unchanged |
| session-teardown, manager-stopped-callback-pins-teardown | (events) | Unchanged |

## 12. Migration

Each step compiles on its own, passes the existing suites named, and can merge alone. Steps 1 to 3
are independent of each other; 4 to 7 are sequential; 8 needs 4 to 7; 9 and 10 are optional.

1. **Close the orphan (CALL-01 as amended).** Store `offer_id` and `deadline` on a
   `PendingIncoming` slot in `reserve_incoming`. Arm one timer there, capturing the slot and the
   prompt registry: on expiry `end_unanswered(peer, generation)`, cancel the prompt, record the
   pause. `withdraw_incoming` also ends an unanswered ringing call for that offer. Remove the
   hand-coded releases at `incoming.rs:297-299` and `:377-379`. Tests: the scratch test, plus a
   decline and an expiry racing an inbound replacement; `offer_protocol.rs`,
   `accepted_offers.rs`, `lifecycle.rs`. About +50 / -55.
2. **Infallible slot and dead variants (CALL-06).** One `lock()` that recovers from poisoning;
   drop the `Result` on slot methods and the arms at `state.rs:512-517`, `idle.rs:244-258`,
   `../internal.rs:313-316`. Delete the eight variants. Compiler and `end_messages.rs`.
3. **Audio-test lease (CALL-07, small).** A guard after `../internal.rs:516` whose `Drop` calls
   `release_if_match`; delete `CallSlot::release`. `media/audio_streams.rs`,
   `media/device_failures.rs`, `call/end_messages.rs`; add a test that drops a running test.
4. **One end (CALL-03).** `end(owner, notice)` reads `hung_up` under the release lock, releases,
   then emits after the lock. Replace the eleven sites. `accept` on an over call emits. Remove the
   dropped `bool`s. Keep `CallControllerOutcome` and `HandshakeDispatch`. `end_messages.rs`, the
   `ends_once` tests in `accepted_offers.rs`, `parked_callbacks.rs`. About -100 / +70.
5. **Carry the id (SESS-08).** `Permit { id, authority, session }` replaces
   `PendingDirectCallSlot`'s `release_snapshot` and `release_if_session_absent`. `start_call`
   returns `Started(CallId)`; `SessionState` stores the id; `call_handshake` takes it and
   `activate(id, S)` checks id and current session. `directory/mod.rs:482-510` loses the cell.
   Tests: `directory/tests.rs:64-142`, `directory/state.rs:1065-1201`, `public_start.rs`; add
   "release and reacquire for the same peer, then adopt, accept and activate with the old token".
   The three bare `start_call.notify_one()` in `room/lifecycle.rs` keep working because a bare
   notification names no id and is discarded, as today.
6. **Held phase (SESS-02).** Move `HeldCalls` into the slot: `Held { acceptance, until, notice }`,
   the timer keyed by id and cancelled by `Call.timer`. `hold`, `resume`, `withdraw` and `hang_up`
   become slot transitions on the one lock; `end_call`'s `hang_up_held_call` branch goes. Delete
   `held_call.rs` production. Tests: `held_call.rs:169-285` move to `slot.rs`;
   `accepted_offers.rs:377-564, 642-818, 914-1031`; add a table at just before, at and after
   expiry with withdrawal and hang-up on either side.
7. **Ringing owns the prompt (SESS-01).** Move the handle into the slot's `PendingIncoming`; the
   reader task (`6`) races handle against deadline; `AcceptPromptGuard` and the registry's map go,
   `PromptLimits` stays. A parked answer becomes a held call (`session: None`); a parked decline
   marks the offer in `IncomingOffers`. `end_call` on a parked prompt ends it at once.
   Tests: `offer_protocol.rs:565-680` with the winning-dial barrier; resolve the prompt while
   parked, then withhold Hello, withdraw, hang up, re-drive before and after the deadline;
   `lifecycle.rs:1655, 2299, 3255, 3304, 3432`; `negotiation_races.rs:345`; both restart scenarios;
   the browser suite for the prompt task on wasm.
8. **Retype (CALL-02).** With 1, 6 and 7 in place the slot already is the phase machine. Replace
   `CallSlotState` + `CallSlotInner` with `Calls`/`CallKind`/`DirectPhase`; fold `OutgoingOffers`
   into `Dialing.offer` and the audio-test registration into `AudioTest` (CALL-07 full); the three
   `Notify` loops become `wait_until(predicate)`; keep `view()` for the 129 test uses of
   `CallSlotState::`. Update CONCEPTS. Browser suite for the microphone. About -350 / +280 at
   this point, on top of steps 1 to 7.
9. **Identity in the API (CALL-04).** `start_call` and `join_room` return `CallId`; every
   `CallState` variant carries `id: Option<CallId>`; `end_call(Option<CallId>)`. Regenerate the
   bindings; Dart drops `_callAttempt` and its checks; `isForUnseenCall` passes `None`; the CLI
   takes an optional id. `state_controller_test.dart`, `contacts_call_target_test.dart`,
   `unseen_call_test.dart`; add "late end_call against a new offer".
10. **Table tests (CALL-10).** One table over (phase, event) with the expected phase and events;
   mutate `end` to ignore the id, then the phase, and check the table fails both times.

Independent and not scheduled here: SESS-03 (crossing rules; one place to decide whether a
crossed offer on the user's own dial prompts), SESS-04 (`ControlReader`), SESS-05, SESS-06,
SESS-07, SESS-09, CALL-05 (doc fix first), CALL-08, CALL-09.

## 13. Verdict table

| Decision | Source | Verdict |
|---|---|---|
| One handle-scoped owner with one std lock, not a task, not in the directory | CALL-02, actor plan | adopt |
| `CallId` = generation; phases `Dialing, `Ringing, `Accepted, `Active, `Held` plus Room, AudioTest, IdentitySwitch | CALL-02 | adopt |
| `Incoming` rides `Dialing` as well as standing alone | SESS-03 finding, `slot.rs:750-755` | adopt; whether it prompts is SESS-03's call |
| `Acceptance.session: Option<Uuid>`; a parked answer goes to `Held` | SESS-01 | adopt |
| The prompt handle lives in the phase; one reader task races answer against deadline | SESS-01, CALL-01 | adopt |
| `Permit { id, authority, session }` with IncomingOwner, OutgoingOwner, Borrowed | SESS-08 | adopt |
| `end(id, notice)` releases, then emits after the lock, inside the method; nothing to act on | CALL-03 | adopt |
| `IncomingOffers`, `WithdrawnOffers`, `PromptLimits` stay in the directory | this review | adopt |
| The port stays on `SessionState`, keyed by `CallId` | this review, against CALL-02 | adopt |
| The ring timer is armed in `reserve_incoming`, not in the slot | this review, against CALL-01 | adopt |
| `end_call(Option<CallId>)`, `None` means current | CALL-04 | adopt |
| Audio-test lease after acquisition, not at request | CALL-07 | adopt the small version |
| Emit under the lock | CALL-02, CALL-03 | reject: the web input and the directory rule both say after |
| Drop the registry's reaper before the slot can cancel the prompt | CALL-01 step 4 | reject |
| Merge `HandshakeDispatch` into `CallEnd` | CALL-03 | reject: 15 lines, two negotiations |
| Port inside the owner | CALL-02 | reject for now: behaviour change at session stop, senders under the global lock |

## 14. Summary

The two reports describe the same owner from two sides. CALL-02 has the type, SESS-02 the
single-lock transitions for hold, resume, withdraw and hang-up, SESS-08 the release authority, and
SESS-01 the reader for a parked prompt. Built separately they add stores; built together one type
holds every fact about the one current call.

The type is a handle-scoped `Calls` with one std lock, where `CallSlot` is cloned today. Its
current call is a `CallId` (the generation) with `hung_up`, `connected`, a cancellation token for
its timers, and a kind: a direct call in one of five phases, `Dialing`, `Ringing`, `Accepted`,
`Active`, `Held`, or a room, an audio test or an identity switch. `Dialing` owns our offer and its
deadline (today's `OutgoingOffers`) and may carry the peer's crossed offer. `Ringing` owns the
peer's offer and the prompt handle, parked or not (today's `PendingIncoming` plus the registry).
`Accepted` and `Held` own the acceptance (today's `Acceptance` and `HeldCalls`). The directory
keeps the session map, candidates, availability, the per-peer offer history, our undelivered
withdrawals, the prompt pause and the change watch. A `Permit { id, authority, session }` says who
may end the call: an incoming owner while current or absent, an outgoing owner only while
current, a borrowed crossed negotiation never.

The transition table has fifteen event rows over six phases and three non-direct kinds, each cell
marked as a next phase with effects, impossible, ignored or an error. Five cells change behaviour
against today, each tied to a finding: a parked answer becomes a held call and a parked decline
marks the offer (SESS-01), a hung-up parked prompt ends at once (SESS-01's five-second wait), an
inbound replacement parks rather than cancels a prompt (CALL-01), a `Withdraw` riding our dial
continues the dial (SESS-03), and a `Withdraw` for an accepted-but-unconnected call ends it
(tightening, needs a test). Walking the 29 call, offer and prompt solution documents through the
table, none of the bugs survives except one known residual: an active call on the caller's side of
a collision replacement ends while the callee's held call waits out its window, bounded by the
HelloAck hold.

The migration is eight steps, each compiling and merging alone: close the orphan (CALL-01), the
infallible slot (CALL-06), the audio-test lease (CALL-07), one end (CALL-03), carry the id
(SESS-08), the held phase (SESS-02), the ringing prompt (SESS-01), then the retype (CALL-02). The
identity in the Flutter API (CALL-04) and table tests (CALL-10) follow. Lines: roughly -100 in
step 4, -50 in step 6, -150 across 5 and 7, and -350 against +280 at step 8, for about -650 to
-800 removed and +500 to +650 added in total, with most of the gain in states rather than lines.

Not verified: nothing was built or run; wasm behaviour of the reader task is argued from the
existing `spawn_local_task` pattern; the Dart re-entrancy audit CALL-05 would need was not done.
