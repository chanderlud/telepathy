//! The rules of the call slot: who gets it, what a call in each state does with an event,
//! what the frontend hears, and that nothing issued for one call reaches the next.
use super::*;
use crate::internal::frontend_events::Heard;
use futures_util::poll;
use iroh::SecretKey;
use std::pin::pin;
use std::sync::Barrier;
use tokio::time::{advance, sleep};

const OFFER: u64 = 0x5f3a_9c1e_d2b4_8e07;
const TICK: Duration = Duration::from_millis(1);

impl Default for CallSlot {
    fn default() -> Self {
        Self::new(FrontendEvents::default())
    }
}

impl CallSlot {
    /// Puts an idle slot straight into a `state` that needs no prompt or acceptance, for
    /// tests that start from it.
    pub(crate) fn try_acquire(&self, state: CallSlotState, peer: Option<PublicKey>) -> bool {
        let phase = match state {
            CallSlotState::PendingOutgoing => Phase::Dialing { offer: None },
            CallSlotState::ActiveDirect => Phase::Active {
                session: Uuid::nil(),
                acceptance: None,
                hung_up: false,
            },
            CallSlotState::RoomCall => return self.acquire(Exclusive::Room).is_some(),
            CallSlotState::AudioTest => return self.acquire(Exclusive::AudioTest).is_some(),
            _ => panic!("{state:?} is reached through an offer"),
        };
        let mut current = self.lock();
        let idle = current.call.is_none();
        if idle {
            current.begin_direct(peer.expect("a direct call has a peer"), phase);
        }
        idle
    }

    /// Makes the user's acceptance of the held call expire `left` from now.
    pub(crate) fn shorten_acceptance(&self, left: Duration) -> Instant {
        let until = Instant::now() + left;
        let mut current = self.lock();
        let (_, direct) = current.direct().unwrap();
        direct.phase.acceptance().unwrap().until = Some(until);
        until
    }

    /// Starts the call `id` on `session`, for a caller whose offer the peer answered or a
    /// callee whose user accepted.
    fn activate_on(&self, id: CallId, session: Uuid) -> bool {
        self.activate(id, session, None, &IncomingOffers::default()) == Activation::Started
    }

    /// Releases the slot whoever owns it.
    pub(crate) fn release(&self) {
        let current = self.lock();
        self.finish(current, None);
    }
}

/// A callee, its slot and one peer that offers it calls on numbered sessions.
struct Callee {
    slot: CallSlot,
    heard: Heard,
    offers: IncomingOffers,
    peer: PublicKey,
}

impl Callee {
    fn new() -> Self {
        let (events, heard) = FrontendEvents::recorded();
        Self {
            slot: CallSlot::new(events),
            heard,
            offers: IncomingOffers::default(),
            peer: peer(),
        }
    }

    fn offer(&self, offer_id: u64, session: Uuid) -> IncomingClaim {
        let offer = PromptOffer {
            offer_id,
            deadline: self.offers.receive(self.peer, offer_id).deadline,
        };
        self.slot
            .claim_incoming(self.peer, offer, session, &self.offers, None)
    }

    /// The peer's `OFFER` rings on a new session.
    fn ringing() -> (Self, Ringing) {
        let callee = Self::new();
        let ringing = callee.ring(OFFER);
        (callee, ringing)
    }

    fn ring(&self, offer_id: u64) -> Ringing {
        let session = Uuid::new_v4();
        let IncomingClaim::Prompting { call, outcome, .. } = self.offer(offer_id, session) else {
            panic!("the offer must ask the user");
        };
        Ringing {
            session,
            call,
            outcome,
        }
    }

    /// The user accepted `OFFER` on a session, whose negotiation goes on with it.
    async fn accepted() -> (Self, Uuid, CallId) {
        let (callee, ringing) = Self::ringing();
        assert!(callee.slot.answer(ringing.call, true));
        assert!(matches!(ringing.outcome.await, Ok(PromptOutcome::Accepted)));
        let owner = callee.slot.snapshot();
        assert_eq!(owner.state, CallSlotState::PendingIncoming);
        (callee, ringing.session, owner.id())
    }

    /// The accepted call lost its session.
    async fn held() -> (Self, CallId) {
        let (callee, session, owner) = Self::accepted().await;
        callee.slot.settle(owner, session, true, notice());
        assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);
        (callee, owner)
    }

    fn hang_up(&self) {
        self.slot.hang_up(self.slot.snapshot().id(), |_, _| {});
    }

    /// Whether `offer_id` gets the call with the user's acceptance on `session`.
    fn continues_on(&self, offer_id: u64, session: Uuid) -> bool {
        match self.offer(offer_id, session) {
            IncomingClaim::Accepted(call) => self.slot.is_current(call.take()),
            _ => false,
        }
    }

    fn ends_heard(&mut self) -> usize {
        let states = self.heard.call_states();
        assert!(
            states
                .iter()
                .all(|state| matches!(state, CallState::CallEnded(..)))
        );
        states.len()
    }
}

/// An open prompt and the negotiation that waits for it.
struct Ringing {
    session: Uuid,
    call: CallId,
    outcome: PendingAnswer,
}

fn notice() -> EndNotice {
    ("Session was stopped".into(), false)
}

fn peer() -> PublicKey {
    SecretKey::generate().public()
}

/// Lets the prompt's task and the timers run, on the paused clock.
async fn settle_tasks() {
    sleep(TICK).await;
}

/// Who gets the slot. An idle slot takes any call. A pending one is matched only by a direct
/// call with the same peer, under the same id, and nothing takes over any other call.
#[tokio::test(start_paused = true)]
async fn a_start_and_an_offer_get_only_a_free_slot_or_one_pending_with_the_peer() {
    type Holder = fn(&Callee);
    let idle: Holder = |_| {};
    let dialing: Holder = |callee| {
        assert!(matches!(
            callee.slot.start(callee.peer),
            StartedCall::Placed(_)
        ));
    };
    let ringing: Holder = |callee| {
        // Dropping the negotiation leaves the prompt open.
        callee.ring(OFFER + 1);
    };
    let other_peer: Holder = |callee| {
        assert!(matches!(callee.slot.start(peer()), StartedCall::Placed(_)));
    };
    let active: Holder = |callee| {
        dialing_then_active(callee);
    };
    fn dialing_then_active(callee: &Callee) {
        callee.slot.start(callee.peer);
        let id = callee.slot.snapshot().id();
        assert!(callee.slot.activate_on(id, Uuid::new_v4()));
    }
    let room: Holder = |callee| {
        assert!(callee.slot.try_acquire(CallSlotState::RoomCall, None));
    };
    let audio_test: Holder = |callee| {
        assert!(callee.slot.try_acquire(CallSlotState::AudioTest, None));
    };

    let placed = CallSlotState::PendingOutgoing;
    let rings = CallSlotState::PendingIncoming;
    let held = CallSlotState::AwaitingRedrive;
    for (name, holder, started, offered) in [
        ("idle", idle, Some(placed), Some(rings)),
        ("dialing", dialing, Some(placed), Some(placed)),
        // Accepting while no session waits for the answer holds the call.
        ("ringing", ringing, Some(held), Some(rings)),
        ("other peer", other_peer, None, None),
        ("active", active, None, None),
        ("room", room, None, None),
        ("audio test", audio_test, None, None),
    ] {
        let callee = Callee::new();
        holder(&callee);
        let before = callee.slot.snapshot();
        let start = callee.slot.start(callee.peer);
        let after = callee.slot.snapshot();
        assert_eq!(start != StartedCall::Busy, started.is_some(), "{name}");
        assert_eq!(after.state, started.unwrap_or(before.state), "{name}");
        if name != "idle" {
            assert_eq!(
                after.generation, before.generation,
                "{name}: a match keeps the id"
            );
        }

        let callee = Callee::new();
        holder(&callee);
        let before = callee.slot.snapshot();
        let claim = callee.offer(OFFER, Uuid::new_v4());
        let after = callee.slot.snapshot();
        match (claim, offered) {
            (IncomingClaim::Prompting { call, .. }, Some(state)) => {
                assert_eq!(after.state, state, "{name}");
                assert_eq!(after.direct_peer, Some(callee.peer), "{name}");
                assert_eq!(call, after.id(), "{name}");
            }
            (IncomingClaim::Crossed(call), Some(CallSlotState::PendingOutgoing)) => {
                assert_eq!(call, after.id());
            }
            (IncomingClaim::Busy { owner, .. }, None) => assert_eq!(owner, after, "{name}"),
            _ => panic!("{name}: unexpected claim"),
        }
        if offered.is_none() || name == "dialing" {
            assert_eq!(after, before, "{name}");
        }
    }
}

/// An id outlives its call. It must reach nothing of the next one, however alike the two are.
#[test]
fn nothing_issued_for_one_call_ends_or_activates_another() {
    let first_peer = peer();
    let session = Uuid::new_v4();
    for (state, peer) in [
        (CallSlotState::PendingOutgoing, Some(first_peer)),
        (CallSlotState::ActiveDirect, Some(first_peer)),
        (CallSlotState::RoomCall, None),
    ] {
        for (next_state, next_peer) in [
            (state, peer),
            (CallSlotState::PendingOutgoing, Some(self::peer())),
            (CallSlotState::ActiveDirect, Some(self::peer())),
            (CallSlotState::RoomCall, None),
        ] {
            let slot = CallSlot::default();
            assert!(slot.try_acquire(state, peer));
            let first = slot.snapshot().id();
            assert!(
                !slot.try_acquire(next_state, next_peer),
                "the slot is taken"
            );
            assert!(slot.end(first, None));
            assert_eq!(slot.snapshot().direct_peer, None);
            assert!(slot.try_acquire(next_state, next_peer));
            let next = slot.snapshot();
            assert_ne!(first, next.id());

            assert!(!slot.end(first, Some(notice())));
            assert!(!slot.activate_on(first, session));
            assert!(!slot.report_connected(first));
            slot.hang_up(first, |_, _| panic!("the call is over"));
            slot.settle(first, session, false, notice());

            assert_eq!(slot.snapshot(), next);
            assert!(slot.end(next.id(), None));
        }
    }
}

/// The call moved to another session. The one that had it can neither start, end nor hold it.
#[tokio::test(start_paused = true)]
async fn only_the_session_that_carries_a_call_settles_it() {
    let (callee, lost, call) = Callee::accepted().await;
    let replacement = Uuid::new_v4();
    assert!(callee.continues_on(OFFER, replacement));
    for session_lost in [true, false] {
        callee.slot.settle(call, lost, session_lost, notice());
        assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);
    }

    assert!(!callee.slot.activate_on(call, lost));
    assert!(callee.slot.activate_on(call, replacement));
    for session_lost in [true, false] {
        callee.slot.settle(call, lost, session_lost, notice());
        assert_eq!(callee.slot.current(), CallSlotState::ActiveDirect);
    }

    callee.slot.settle(call, replacement, true, notice());
    assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);
    assert!(!callee.slot.report_connected(call), "no controller runs it");

    // Nothing sends the user's own offer again once it was answered.
    let mut caller = Callee::new();
    caller.slot.start(caller.peer);
    let call = caller.slot.snapshot().id();
    assert!(caller.slot.activate_on(call, replacement));
    caller.slot.settle(call, replacement, true, notice());
    assert_eq!(caller.slot.current(), CallSlotState::Idle);
    assert_eq!(caller.ends_heard(), 1);
}

/// A hang-up ends every call at once except the one a controller still has to stop, and the
/// frontend hears nothing of it either way.
#[tokio::test(start_paused = true)]
async fn a_hang_up_frees_the_slot_unless_a_controller_runs_the_call() {
    let mut callee = Callee::new();
    callee.slot.start(callee.peer);
    let call = callee.slot.snapshot().id();
    let offer = callee.slot.own_offer(call).unwrap();
    // The peer never heard of an offer that no session sent.
    callee
        .slot
        .hang_up(call, |_, _| panic!("nothing to withdraw"));
    assert!(!callee.slot.sending_own_offer(call));

    callee.slot.start(callee.peer);
    let unsent = offer;
    let call = callee.slot.snapshot().id();
    let offer = callee.slot.own_offer(call).unwrap();
    assert_ne!(offer.id, unsent.id);
    assert!(callee.slot.sending_own_offer(call));
    let mut withdrawn = None;
    callee
        .slot
        .hang_up(call, |peer, offer_id| withdrawn = Some((peer, offer_id)));
    assert_eq!(withdrawn, Some((callee.peer, offer.id)));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert!(callee.slot.own_offer(call).is_none());
    assert!(!callee.slot.activate_on(call, Uuid::new_v4()));
    let started = callee.slot.start(callee.peer);
    assert!(matches!(started, StartedCall::Placed(next) if next != call));
    callee.slot.release();

    let (mut connecting, session, call) = Callee::accepted().await;
    connecting.hang_up();
    assert_eq!(connecting.slot.current(), CallSlotState::Idle);
    assert!(!connecting.slot.activate_on(call, session));
    assert_eq!(connecting.ends_heard(), 0);

    let (mut active, session, call) = Callee::accepted().await;
    assert!(active.slot.activate_on(call, session));
    active.hang_up();
    assert_eq!(active.slot.current(), CallSlotState::ActiveDirect);
    active.slot.hang_up_requested(call).await;
    assert!(!active.slot.report_connected(call));
    assert!(!active.continues_on(OFFER, Uuid::new_v4()));
    active.slot.settle(call, session, true, notice());
    assert_eq!(active.slot.current(), CallSlotState::Idle);
    assert_eq!(active.ends_heard(), 0);
    assert_eq!(callee.ends_heard(), 0);
}

/// Every session that places a call sends the same offer, with the deadline from the first.
#[tokio::test(start_paused = true)]
async fn a_call_keeps_its_offer_and_the_offers_first_deadline() {
    let callee = Callee::new();
    callee.slot.start(callee.peer);
    let call = callee.slot.snapshot().id();
    let first = callee.slot.own_offer(call).unwrap();
    assert_eq!(first.deadline, None);
    let deadline = callee.slot.own_offer_deadline(call, REDRIVE_WINDOW);
    advance(REDRIVE_WINDOW / 2).await;

    let again = callee.slot.own_offer(call).unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(again.deadline, Some(deadline));
    assert_eq!(
        callee.slot.own_offer_deadline(call, REDRIVE_WINDOW),
        deadline
    );

    callee.hang_up();
    callee.slot.start(callee.peer);
    let next = callee.slot.own_offer(callee.slot.snapshot().id()).unwrap();
    assert_ne!(next.id, first.id);
    assert_eq!(next.deadline, None);
}

#[tokio::test]
async fn a_wait_for_release_ends_with_the_call_or_the_next_one() {
    let slot = CallSlot::default();
    assert!(slot.try_acquire(CallSlotState::ActiveDirect, Some(peer())));
    let owner = slot.snapshot();
    let waiter = {
        let slot = slot.clone();
        tokio::spawn(async move { slot.wait_for_release(owner).await })
    };
    tokio::task::yield_now().await;
    assert!(!waiter.is_finished());

    slot.release();
    assert!(slot.try_acquire(CallSlotState::ActiveDirect, owner.direct_peer));

    waiter.await.unwrap();

    // The peer replaced the offer that rings.
    let (callee, first) = Callee::ringing();
    let mut released = pin!(callee.slot.wait_until_over(first.call));
    assert!(poll!(&mut released).is_pending());
    callee.ring(OFFER + 1);
    assert!(poll!(&mut released).is_ready());
}

/// What the owner of nothing ends when a contact is removed, the iteration drains or a session
/// retires. The frontend hears of the user's own call. A prompt closes by itself.
#[tokio::test(start_paused = true)]
async fn a_call_nobody_answered_ends_without_its_session() {
    let mut callee = Callee::new();
    callee.slot.start(callee.peer);
    callee.slot.abandon(Some(peer()));
    callee.slot.end_own_call(peer(), notice());
    assert_eq!(callee.slot.current(), CallSlotState::PendingOutgoing);
    callee.slot.end_own_call(callee.peer, notice());
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 1);

    let (mut callee, ringing) = Callee::ringing();
    settle_tasks().await;
    callee.slot.end_own_call(callee.peer, notice());
    assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);
    callee.slot.abandon(Some(callee.peer));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert!(ringing.outcome.await.is_err());
    settle_tasks().await;
    assert!(callee.heard.is_closed(ringing.call));
    assert_eq!(callee.ends_heard(), 0);

    for state in [
        CallSlotState::Idle,
        CallSlotState::ActiveDirect,
        CallSlotState::RoomCall,
        CallSlotState::AudioTest,
    ] {
        let slot = CallSlot::default();
        if state != CallSlotState::Idle {
            assert!(slot.try_acquire(state, Some(peer())));
        }
        let owner = slot.snapshot();
        slot.abandon(None);
        slot.end_ringing(peer(), None);
        assert_eq!(slot.current(), state);
        assert_eq!(slot.snapshot().generation, owner.generation);
    }
}

#[tokio::test(start_paused = true)]
async fn an_acceptance_carries_over_to_each_replacement_once() {
    let (callee, accepted_on, _) = Callee::accepted().await;
    let (replacement, next) = (Uuid::new_v4(), Uuid::new_v4());

    assert!(
        !callee.continues_on(OFFER, accepted_on),
        "the session the user accepted on has already used the acceptance"
    );
    assert!(callee.continues_on(OFFER, replacement));
    assert!(
        !callee.continues_on(OFFER, replacement),
        "a replay on the replacement must not be answered for the user"
    );
    assert!(callee.continues_on(OFFER, next));
    assert!(!callee.continues_on(OFFER + 1, Uuid::new_v4()));
}

/// Only the peer the user accepted can go on with the call, whatever offer another one names.
#[tokio::test(start_paused = true)]
async fn another_peer_gets_nothing_of_an_accepted_call() {
    let (accepted, ..) = Callee::accepted().await;
    let (held, _) = Callee::held().await;
    for mut callee in [accepted, held] {
        let before = callee.slot.snapshot();
        let accepted = std::mem::replace(&mut callee.peer, peer());

        assert!(matches!(callee.slot.start(callee.peer), StartedCall::Busy));
        let claim = callee.offer(OFFER, Uuid::new_v4());
        assert!(matches!(claim, IncomingClaim::Busy { .. }));
        callee.slot.withdraw(callee.peer, OFFER, &callee.offers);
        callee.slot.end_own_call(callee.peer, notice());
        callee.slot.end_ringing(callee.peer, None);
        callee.slot.abandon(Some(callee.peer));
        assert_eq!(callee.slot.snapshot(), before);

        callee.peer = accepted;
        assert!(callee.continues_on(OFFER, Uuid::new_v4()));
        assert_eq!(callee.ends_heard(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn an_acceptance_ends_with_its_call_a_hang_up_or_a_withdrawal() {
    type End = fn(&Callee, CallId);
    let ended: End = |callee, owner| assert!(callee.slot.end(owner, None));
    let ended_and_rings_again: End = |callee, owner| {
        assert!(callee.slot.end(owner, None));
        callee.ring(OFFER + 1);
    };
    let hung_up: End = |callee, _| callee.hang_up();
    let withdrawn: End = |callee, _| callee.slot.withdraw(callee.peer, OFFER, &callee.offers);
    let removed: End = |callee, _| callee.slot.abandon(Some(callee.peer));
    for end in [ended, ended_and_rings_again, hung_up, withdrawn, removed] {
        let (callee, _, owner) = Callee::accepted().await;
        let another = Uuid::new_v4();
        assert!(
            callee
                .slot
                .can_carry_acceptance(callee.peer, OFFER, another)
        );

        end(&callee, owner);

        assert!(!callee.continues_on(OFFER, another));
    }
}

#[tokio::test(start_paused = true)]
async fn an_acceptance_expires_from_the_first_answer_however_often_it_is_carried() {
    let (callee, ..) = Callee::accepted().await;

    advance(REDRIVE_WINDOW / 2).await;
    assert!(callee.continues_on(OFFER, Uuid::new_v4()));
    advance(REDRIVE_WINDOW / 2).await;

    assert!(!callee.continues_on(OFFER, Uuid::new_v4()));
}

/// Everything that can resolve a held call, on either side of the moment the acceptance
/// expires.
#[tokio::test(start_paused = true)]
async fn a_held_call_resolves_once_around_its_expiry() {
    type Step = fn(&Callee, CallId);
    let redriven: Step = |callee, _| {
        callee.continues_on(OFFER, Uuid::new_v4());
    };
    let withdrawn: Step = |callee, _| callee.slot.withdraw(callee.peer, OFFER, &callee.offers);
    let hung_up: Step = |callee, _| callee.hang_up();
    let removed: Step = |callee, _| callee.slot.abandon(Some(callee.peer));
    for (step, state, ends) in [
        (redriven, CallSlotState::PendingIncoming, 0),
        (withdrawn, CallSlotState::Idle, 1),
        (hung_up, CallSlotState::Idle, 0),
        (removed, CallSlotState::Idle, 1),
    ] {
        let (mut callee, owner) = Callee::held().await;
        sleep(REDRIVE_WINDOW - 5 * TICK).await;
        step(&callee, owner);
        sleep(10 * TICK).await;
        assert_eq!(callee.slot.current(), state);
        assert_eq!(callee.ends_heard(), ends);

        let (mut callee, owner) = Callee::held().await;
        sleep(REDRIVE_WINDOW + TICK).await;
        assert_eq!(callee.slot.current(), CallSlotState::Idle);
        step(&callee, owner);
        assert_eq!(callee.ends_heard(), 1, "the expiry reported the end");
    }

    let (mut callee, session, owner) = Callee::accepted().await;
    sleep(REDRIVE_WINDOW).await;
    callee.slot.settle(owner, session, true, notice());
    assert_eq!(
        callee.slot.current(),
        CallSlotState::Idle,
        "too late to hold"
    );
    assert_eq!(callee.ends_heard(), 1);
}

/// The hang-up on the first call was preempted until a second one was held.
#[tokio::test(start_paused = true)]
async fn a_late_hang_up_leaves_a_newer_held_call_alone() {
    let (callee, first) = Callee::held().await;
    callee.slot.abandon(Some(callee.peer));
    let ringing = callee.ring(OFFER + 1);
    assert!(callee.slot.answer(ringing.call, true));
    assert!(ringing.outcome.await.is_ok());
    let second = callee.slot.snapshot().id();
    callee.slot.settle(second, ringing.session, true, notice());

    callee.slot.hang_up(first, |_, _| {});

    assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);
    callee.slot.hang_up(second, |_, _| {});
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
}

/// Run against the hold and the re-drive in every order the scheduler produces, a hang-up
/// always ends the call.
#[tokio::test(flavor = "multi_thread")]
async fn a_hang_up_wins_against_a_hold_and_a_redrive_in_any_order() {
    for _ in 0..1_000 {
        let (callee, session, call) = Callee::accepted().await;
        let slot = callee.slot.clone();
        let start = Arc::new(Barrier::new(2));
        let negotiation = {
            let start = Arc::clone(&start);
            tokio::task::spawn_blocking(move || {
                start.wait();
                callee.slot.settle(call, session, true, notice());
                callee.continues_on(OFFER, Uuid::new_v4());
                callee
            })
        };
        start.wait();
        slot.hang_up(call, |_, _| {});

        let mut callee = negotiation.await.unwrap();
        assert!(!slot.is_current(call));
        assert_eq!(callee.ends_heard(), 0);
    }
}

/// SESS-01: whatever happens to a prompt while no session waits for its answer, the call is
/// over or held, and a user who accepted hears one end.
#[tokio::test(start_paused = true)]
async fn a_prompt_without_a_session_still_settles_its_call() {
    type Event = fn(&Callee, CallId);
    let accept: Event = |callee, call| assert!(callee.slot.answer(call, true));
    let decline: Event = |callee, call| assert!(callee.slot.answer(call, false));
    let hang_up: Event = |callee, _| callee.hang_up();
    let withdraw: Event = |callee, _| callee.slot.withdraw(callee.peer, OFFER, &callee.offers);
    let start: Event = |callee, _| {
        let started = callee.slot.start(callee.peer);
        assert!(matches!(started, StartedCall::Answered(_)));
    };
    let withdraw_another: Event =
        |callee, _| callee.slot.withdraw(callee.peer, OFFER + 1, &callee.offers);
    let nothing: Event = |_, _| {};
    for (name, event, state, declined) in [
        ("accept", accept, CallSlotState::AwaitingRedrive, false),
        ("start", start, CallSlotState::AwaitingRedrive, false),
        ("decline", decline, CallSlotState::Idle, true),
        ("hang up", hang_up, CallSlotState::Idle, true),
        ("withdraw", withdraw, CallSlotState::Idle, false),
        (
            "withdraw another offer",
            withdraw_another,
            CallSlotState::PendingIncoming,
            false,
        ),
        ("nothing", nothing, CallSlotState::PendingIncoming, false),
    ] {
        let (mut callee, ringing) = Callee::ringing();
        let Ringing { outcome, call, .. } = ringing;
        settle_tasks().await;
        drop(outcome);

        event(&callee, call);
        settle_tasks().await;

        assert_eq!(callee.slot.current(), state, "{name}");
        assert_eq!(callee.ends_heard(), 0, "{name}");
        let offer = callee.offers.receive(callee.peer, OFFER);
        assert_eq!(
            offer.over(offer.deadline) == Some(OfferOver::Declined),
            declined,
            "{name}"
        );
        if state == CallSlotState::AwaitingRedrive {
            assert!(callee.continues_on(OFFER, Uuid::new_v4()), "{name}");
        }

        sleep(REDRIVE_WINDOW + TICK).await;
        if state == CallSlotState::PendingIncoming {
            assert_eq!(callee.slot.current(), CallSlotState::Idle);
            assert!(callee.heard.is_closed(call), "the prompt expired");
        }
    }

    let (mut callee, ringing) = Callee::ringing();
    let Ringing { outcome, call, .. } = ringing;
    settle_tasks().await;
    drop(outcome);
    assert!(callee.slot.answer(call, true));
    sleep(REDRIVE_WINDOW + 2 * TICK).await;
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 1, "no offer followed the acceptance");
}

/// The offer moves to another session. The prompt, its deadline and its call stay, and only
/// the newest negotiation hears the outcome.
#[tokio::test(start_paused = true)]
async fn an_open_prompt_moves_with_its_offer() {
    let (mut callee, first) = Callee::ringing();
    sleep(REDRIVE_WINDOW / 2).await;
    let claim = callee.offer(OFFER, Uuid::new_v4());
    let IncomingClaim::Prompting {
        call,
        outcome,
        transferred: true,
    } = claim
    else {
        panic!("the open prompt continues on the new session");
    };
    assert_eq!(call, first.call);
    assert!(first.outcome.await.is_err());

    sleep(REDRIVE_WINDOW / 2 + TICK).await;

    assert!(matches!(outcome.await, Ok(PromptOutcome::Unanswered)));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert!(callee.heard.is_closed(first.call));
    assert_eq!(callee.heard.prompts_shown(), 1, "the user was asked once");

    // Another offer is another call, which prompts again.
    let mut callee = Callee::new();
    let first = callee.ring(OFFER);
    settle_tasks().await;
    let second = callee.ring(OFFER + 1);
    assert_ne!(first.call, second.call);
    settle_tasks().await;
    assert!(first.outcome.await.is_err());
    assert!(callee.heard.is_closed(first.call));
    assert!(!callee.heard.is_closed(second.call));
}

/// Calling the peer accepts the offers that cross the call, on every session they arrive on
/// and for as long as the call lasts. A withdrawal of one leaves the user's call alone.
#[tokio::test(start_paused = true)]
async fn the_users_own_call_accepts_a_crossing_offer_without_asking() {
    let mut callee = Callee::new();
    callee.slot.start(callee.peer);
    let own_call = callee.slot.snapshot();
    let claim = callee.offer(OFFER, Uuid::new_v4());
    assert!(matches!(claim, IncomingClaim::Crossed(_)));
    let claim = callee.offer(OFFER, Uuid::new_v4());
    assert!(matches!(claim, IncomingClaim::Crossed(_)));
    advance(2 * REDRIVE_WINDOW).await;
    let claim = callee.offer(OFFER, Uuid::new_v4());
    assert!(matches!(claim, IncomingClaim::Over(OfferOver::Expired)));
    let claim = callee.offer(OFFER + 1, Uuid::new_v4());
    assert!(matches!(claim, IncomingClaim::Crossed(_)));

    callee.slot.withdraw(callee.peer, OFFER + 1, &callee.offers);
    assert_eq!(callee.slot.snapshot(), own_call);

    let id = own_call.id();
    let session = Uuid::new_v4();
    let claim = callee.offer(OFFER + 2, session);
    assert!(matches!(claim, IncomingClaim::Crossed(_)));
    let answered = Some(OFFER + 2);
    let activation = callee.slot.activate(id, session, answered, &callee.offers);
    assert_eq!(activation, Activation::Started);
    callee.slot.settle(id, session, true, notice());
    assert!(
        callee.continues_on(OFFER + 2, Uuid::new_v4()),
        "the call that answered the offer is held like any other"
    );
    settle_tasks().await;
    assert_eq!(callee.heard.prompts_shown(), 0);
    assert_eq!(callee.ends_heard(), 0);
}

/// Until the app answers the crossing offer, the user's own call goes on. After that the
/// peer has left the running call, which is not held because nobody will send the offer
/// again.
#[tokio::test(start_paused = true)]
async fn a_withdrawal_decides_a_crossed_call_by_whether_it_was_answered() {
    for answered_first in [false, true] {
        let callee = Callee::new();
        callee.slot.start(callee.peer);
        let own_call = callee.slot.snapshot();
        let (id, session) = (own_call.id(), Uuid::new_v4());
        let own_offer = callee.slot.own_offer(id).unwrap().id;
        assert!(matches!(
            callee.offer(OFFER, session),
            IncomingClaim::Crossed(_)
        ));
        let answer = || {
            callee
                .slot
                .activate(id, session, Some(OFFER), &callee.offers)
        };
        let withdraw = || callee.slot.withdraw(callee.peer, OFFER, &callee.offers);

        if answered_first {
            assert_eq!(answer(), Activation::Started);
            withdraw();
            assert!(callee.slot.is_withdrawn(id));
            callee.slot.settle(id, session, true, notice());
            assert_eq!(callee.slot.current(), CallSlotState::Idle);
        } else {
            withdraw();
            assert_eq!(answer(), Activation::OfferWithdrawn);
            assert_eq!(callee.slot.snapshot(), own_call);
            assert_eq!(callee.slot.own_offer(id).unwrap().id, own_offer);
            assert!(callee.slot.activate_on(id, session), "the peer answers it");
        }
    }
}

/// An offer that ended while its negotiation was on the way to the slot gets nothing, however
/// it ended. The user's own call to the peer goes on.
#[tokio::test(start_paused = true)]
async fn an_offer_that_is_over_claims_nothing() {
    type End = fn(&Callee);
    let withdrawn: End = |callee| callee.offers.withdraw(callee.peer, OFFER);
    let declined: End = |callee| callee.offers.declined(callee.peer, OFFER);
    let nothing: End = |_| {};
    for (end, waited, over) in [
        (withdrawn, Duration::ZERO, OfferOver::Withdrawn),
        (declined, Duration::ZERO, OfferOver::Declined),
        (nothing, REDRIVE_WINDOW, OfferOver::Expired),
    ] {
        for dialing in [false, true] {
            let callee = Callee::new();
            if dialing {
                callee.slot.start(callee.peer);
            }
            let before = callee.slot.snapshot();
            callee.offers.receive(callee.peer, OFFER);
            end(&callee);
            advance(waited).await;

            let claim = callee.offer(OFFER, Uuid::new_v4());

            assert!(matches!(claim, IncomingClaim::Over(found) if found == over));
            assert_eq!(callee.slot.snapshot(), before);
        }
    }
}

/// Something else ends the call before the user's answer arrives. The answer is refused, so the
/// frontend shows no call and there is no end to report, and it leaves a newer call alone.
#[tokio::test(start_paused = true)]
async fn an_answer_that_comes_too_late_is_refused() {
    type Close = fn(&Callee);
    let withdrawn: Close = |callee| callee.slot.withdraw(callee.peer, OFFER, &callee.offers);
    let removed: Close = |callee| callee.slot.abandon(None);
    let replaced: Close = |callee| {
        callee.ring(OFFER + 1);
    };
    let hung_up: Close = |callee| callee.hang_up();
    let answered: Close = |callee| {
        assert!(callee.slot.answer(callee.slot.snapshot().id(), false));
    };
    for (close, told_to_close) in [
        (withdrawn, true),
        (removed, true),
        (replaced, true),
        (hung_up, true),
        (answered, false),
    ] {
        let (mut callee, ringing) = Callee::ringing();
        close(&callee);
        let after = callee.slot.snapshot();

        for accept in [true, false] {
            assert!(!callee.slot.answer(ringing.call, accept));
        }

        assert_eq!(callee.slot.snapshot(), after);
        assert_eq!(callee.ends_heard(), 0);
        assert_eq!(callee.heard.is_closed(ringing.call), told_to_close);
    }
}

/// The frontend cannot show the prompt. The caller is told at once and not after the deadline.
#[tokio::test(start_paused = true)]
async fn a_prompt_that_cannot_be_shown_ends_its_call_at_once() {
    let (mut callee, ringing) = Callee::ringing();

    callee.heard.fail_prompt(ringing.call);
    settle_tasks().await;

    assert!(matches!(ringing.outcome.await, Ok(PromptOutcome::NotShown)));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 0);
    assert!(
        matches!(
            callee.offer(OFFER + 1, Uuid::new_v4()),
            IncomingClaim::Prompting { .. }
        ),
        "the user turned nobody down"
    );
}

/// The negotiation leaves its prompt in the moment the user accepts. Whoever comes second, the
/// call is with the negotiation or held, and never left behind.
#[tokio::test(flavor = "multi_thread")]
async fn an_acceptance_is_never_lost_between_a_prompt_and_its_negotiation() {
    for _ in 0..2_000 {
        let (callee, ringing) = Callee::ringing();
        let Ringing { outcome, call, .. } = ringing;
        let start = Arc::new(Barrier::new(2));
        let user = {
            let (slot, start) = (callee.slot.clone(), Arc::clone(&start));
            tokio::task::spawn_blocking(move || {
                start.wait();
                assert!(slot.answer(call, true));
            })
        };
        start.wait();
        std::thread::yield_now();
        drop(outcome);
        user.await.unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while callee.slot.current() != CallSlotState::AwaitingRedrive {
            assert!(
                Instant::now() < deadline,
                "the accepted call must be held; it is {:?}",
                callee.slot.current()
            );
            tokio::task::yield_now().await;
        }
    }
}

/// The frontend cannot tell which call a state belongs to. A call that waits for the slot
/// connects as soon as it is free, and the end of the call before it must come first.
#[tokio::test(flavor = "multi_thread")]
async fn a_calls_end_is_heard_before_anything_of_the_next_call() {
    const ROUNDS: usize = 20_000;
    // A round needs two threads at once, which a busy machine can take long to run.
    const TIME_BUDGET: Duration = Duration::from_secs(20);
    let (events, mut heard) = FrontendEvents::recorded();
    let slot = CallSlot::new(events);
    let peer = peer();
    let started = std::time::Instant::now();
    let mut rounds = 0;
    while rounds < ROUNDS && started.elapsed() < TIME_BUDGET {
        rounds += 1;
        slot.try_acquire(CallSlotState::ActiveDirect, Some(peer));
        let first = slot.snapshot().id();
        let start = Arc::new(Barrier::new(2));
        let next = {
            let (slot, start) = (slot.clone(), Arc::clone(&start));
            tokio::task::spawn_blocking(move || {
                start.wait();
                while !slot.try_acquire(CallSlotState::ActiveDirect, Some(peer)) {
                    std::hint::spin_loop();
                }
                slot.report_connected(slot.snapshot().id());
            })
        };
        start.wait();
        assert!(slot.end(first, Some(notice())));
        next.await.unwrap();
        slot.release();
    }

    let states = heard.call_states();
    assert_eq!(states.len(), 2 * rounds);
    let out_of_order = states
        .chunks(2)
        .filter(|round| !matches!(round, [CallState::CallEnded(..), CallState::Connected]))
        .count();
    assert_eq!(out_of_order, 0, "of {rounds} rounds");
}

/// The caller sends the accepted offer again, and the session that claims it goes away before
/// it reads the answer. The call is held as before and ends when the acceptance does.
#[tokio::test(start_paused = true)]
async fn a_carried_call_that_nobody_reads_is_held_until_the_acceptance_ends() {
    let (mut callee, call) = Callee::held().await;
    let claim = callee.offer(OFFER, Uuid::new_v4());
    assert!(matches!(&claim, IncomingClaim::Accepted(_)));
    assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);

    drop(claim);

    assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);
    assert!(callee.slot.is_current(call));
    assert_eq!(callee.ends_heard(), 0);
    sleep(REDRIVE_WINDOW + TICK).await;
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 1);
}

/// The negotiation that placed the user's own call gave it up. With the session lost the
/// call stays for a replacement to place.
#[tokio::test(start_paused = true)]
async fn the_users_own_call_ends_when_its_negotiation_gives_it_up_on_a_live_session() {
    let mut caller = Callee::new();
    caller.slot.start(caller.peer);
    let call = caller.slot.snapshot().id();
    let session = Uuid::new_v4();

    caller.slot.settle(call, session, true, notice());
    assert_eq!(caller.slot.current(), CallSlotState::PendingOutgoing);
    assert_eq!(caller.ends_heard(), 0);

    caller.slot.settle(call, session, false, notice());
    assert_eq!(caller.slot.current(), CallSlotState::Idle);
    let states = caller.heard.call_states();
    assert!(
        matches!(states.as_slice(), [CallState::CallEnded(message, false)] if *message == notice().0),
        "{states:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_held_call_that_expires_ends_with_the_notice_it_was_held_with() {
    let (mut callee, session, owner) = Callee::accepted().await;
    let held_with: EndNotice = ("Mateo García hat aufgelegt".into(), true);
    callee.slot.settle(owner, session, true, held_with.clone());
    assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);

    sleep(REDRIVE_WINDOW + TICK).await;

    let states = callee.heard.call_states();
    assert!(
        matches!(states.as_slice(), [CallState::CallEnded(message, true)] if *message == held_with.0),
        "{states:?}"
    );
}

/// A goodbye names no offer, so the session that reads it says which offer its caller left.
/// Only a call that waits for that offer ends.
#[tokio::test(start_paused = true)]
async fn a_caller_that_left_ends_only_the_call_that_waits_for_its_offer() {
    let (mut callee, ringing) = Callee::ringing();
    settle_tasks().await;
    callee.slot.caller_left(callee.peer, OFFER + 1);
    callee.slot.caller_left(peer(), OFFER);
    assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);
    callee.slot.caller_left(callee.peer, OFFER);
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert!(ringing.outcome.await.is_err());
    assert!(callee.heard.is_closed(ringing.call));
    assert_eq!(callee.ends_heard(), 0);

    let (mut callee, ..) = Callee::accepted().await;
    callee.slot.caller_left(callee.peer, OFFER + 1);
    callee.slot.withdraw(callee.peer, OFFER + 1, &callee.offers);
    assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);
    callee.slot.caller_left(callee.peer, OFFER);
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    let states = callee.heard.call_states();
    assert!(
        matches!(states.as_slice(), [CallState::CallEnded(message, true)] if message.is_empty()),
        "{states:?}"
    );

    // A controller ends an active call itself, but nothing re-drives it any more.
    let (mut callee, session, owner) = Callee::accepted().await;
    assert!(callee.slot.activate_on(owner, session));
    callee.slot.caller_left(callee.peer, OFFER);
    assert_eq!(callee.slot.current(), CallSlotState::ActiveDirect);
    callee.slot.settle(owner, session, true, notice());
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_failed_negotiation_ends_only_the_call_that_still_rings_for_it() {
    let (callee, ringing) = Callee::ringing();
    callee
        .slot
        .end_ringing(callee.peer, Some(CallId(ringing.call.0 + 1)));
    callee.slot.end_ringing(peer(), Some(ringing.call));
    assert_eq!(callee.slot.current(), CallSlotState::PendingIncoming);
    callee.slot.end_ringing(callee.peer, Some(ringing.call));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);

    let (callee, ..) = Callee::accepted().await;
    callee.slot.end_ringing(callee.peer, None);
    assert_eq!(
        callee.slot.current(),
        CallSlotState::PendingIncoming,
        "the user accepted it"
    );
}

/// The negotiation stopped waiting in the moment the user accepted, and its session is
/// still there. No other session sends the offer again, so the call is not held.
#[tokio::test(start_paused = true)]
async fn an_acceptance_left_unread_on_a_live_session_ends_its_call() {
    let (mut callee, ringing) = Callee::ringing();
    assert!(callee.slot.answer(ringing.call, true));

    ringing.outcome.leave(false);

    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert_eq!(callee.ends_heard(), 1);
}

#[tokio::test(start_paused = true)]
async fn observations_name_the_call_and_the_moment_they_were_made_for() {
    let slot = CallSlot::default();
    assert!(!slot.can_carry_acceptance(peer(), OFFER, Uuid::new_v4()));
    assert!(slot.try_acquire(CallSlotState::ActiveDirect, Some(peer())));
    let owner = slot.snapshot();
    assert!(slot.is_current(owner.id()));
    assert!(!slot.is_current(CallId(owner.generation + 1)));

    let mut changed = pin!(slot.wait_for_change(owner));
    assert!(poll!(&mut changed).is_pending());
    slot.release();
    assert!(poll!(&mut changed).is_ready());
    assert!(!slot.is_current(owner.id()));
    assert!(poll!(pin!(slot.wait_for_change(owner))).is_ready());

    // An offer's deadline is one window after its first write, also for a call that is over.
    let peer = peer();
    slot.start(peer);
    let call = slot.snapshot().id();
    slot.own_offer(call).unwrap();
    let written = Instant::now();
    assert_eq!(
        slot.own_offer_deadline(call, REDRIVE_WINDOW),
        written + REDRIVE_WINDOW
    );
    advance(TICK).await;
    assert_eq!(
        slot.own_offer_deadline(call, REDRIVE_WINDOW),
        written + REDRIVE_WINDOW
    );
    slot.hang_up(call, |_, _| {});
    assert_eq!(
        slot.own_offer_deadline(call, REDRIVE_WINDOW),
        Instant::now() + REDRIVE_WINDOW
    );
}

#[test]
fn a_lease_holds_the_slot_until_it_is_dropped_and_frees_no_later_owner() {
    let slot = CallSlot::default();
    let lease = CallSlotLease::acquire(&slot, Exclusive::AudioTest).expect("the slot is idle");
    assert_eq!(slot.current(), CallSlotState::AudioTest);
    assert!(slot.is_current(lease.id()));
    assert!(CallSlotLease::acquire(&slot, Exclusive::Room).is_none());
    drop(lease);
    assert_eq!(slot.current(), CallSlotState::Idle);

    let lease = CallSlotLease::acquire(&slot, Exclusive::IdentitySwitch).expect("idle again");
    assert_eq!(slot.current(), CallSlotState::IdentitySwitch);
    slot.release();
    assert!(slot.try_acquire(CallSlotState::RoomCall, None));
    drop(lease);
    assert_eq!(slot.current(), CallSlotState::RoomCall);
}

/// The peer moves on to another offer while its prompts are paused. The prompt that rang
/// closes, and the new offer gets neither a prompt nor the slot.
#[tokio::test(start_paused = true)]
async fn an_offer_of_a_paused_peer_still_closes_the_prompt_it_replaces() {
    let mut callee = Callee::new();
    callee.ring(OFFER);
    callee.ring(OFFER + 1);
    let third = callee.ring(OFFER + 2);
    settle_tasks().await;

    let claim = callee.offer(OFFER + 3, Uuid::new_v4());

    assert!(matches!(claim, IncomingClaim::Paused));
    assert_eq!(callee.slot.current(), CallSlotState::Idle);
    assert!(third.outcome.await.is_err());
    assert!(callee.heard.is_closed(third.call));
    assert_eq!(callee.heard.prompts_shown(), 3);
    assert_eq!(callee.ends_heard(), 0);
}

/// Nobody told these calls why they are over, so the user reads that the session stopped,
/// as something this side did.
#[tokio::test(start_paused = true)]
async fn a_call_that_ends_without_its_session_tells_the_user_that_the_session_stopped() {
    fn stopped(states: &[CallState]) -> bool {
        matches!(states, [CallState::CallEnded(message, false)] if message == "The session was stopped")
    }

    // The contact was removed while the accepted call was set up.
    let (mut callee, ..) = Callee::accepted().await;
    callee.slot.abandon(Some(callee.peer));
    let states = callee.heard.call_states();
    assert!(stopped(&states), "abandoned: {states:?}");

    // The user accepted while the caller moved its offer, and the offer never came again.
    let (mut callee, ringing) = Callee::ringing();
    ringing.outcome.leave(true);
    assert!(callee.slot.answer(ringing.call, true));
    assert_eq!(callee.slot.current(), CallSlotState::AwaitingRedrive);
    sleep(REDRIVE_WINDOW + TICK).await;
    let states = callee.heard.call_states();
    assert!(stopped(&states), "held from the start: {states:?}");

    // The negotiation stopped waiting in the moment the user accepted.
    let (mut callee, ringing) = Callee::ringing();
    assert!(callee.slot.answer(ringing.call, true));
    ringing.outcome.leave(false);
    let states = callee.heard.call_states();
    assert!(stopped(&states), "acceptance left unread: {states:?}");
}
