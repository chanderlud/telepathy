use super::{
    CALLER_OFFER_MARGIN, DEADLINE_SLACK, HELLO_TIMEOUT, ScriptedCallerSession, holds_within,
    slot_state,
};
use crate::harness::{
    ScriptedControl, ScriptedRejectReason, init_test_tracing, send_scripted_control,
};
use futures_util::{SinkExt, StreamExt};
use speedy::Readable;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_core::engine::call::slot::CallSlotState;
use tokio::time::{Instant, sleep};

/// A small generator, so that a seed names one run of a randomized test.
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

/// The peer sends every message in an order no app does, with offer ids of its own, of
/// the user's calls and of no call, while the user calls, accepts and hangs up. Whatever
/// that leads to, a hang-up frees the call slot and the session still carries a call.
#[tokio::test(flavor = "multi_thread")]
async fn ms_calls_stress_messages_in_any_order_leave_the_session_usable() {
    init_test_tracing();
    let seeds = std::env::var("MS_CALLS_STORM_SEEDS").unwrap_or_else(|_| "20261227".into());
    for seed in seeds.split(',') {
        let seed: u64 = seed.trim().parse().expect("seeds are numbers");
        messages_in_any_order(seed).await;
    }
}

async fn messages_in_any_order(seed: u64) {
    const STEPS: usize = 400;
    let mut random = Xorshift(seed | 1);
    let ScriptedCallerSession {
        callee: app,
        accept_probe: prompts,
        caller: peer,
        endpoint,
        predecessor: _connection,
        mut send,
        _recv: mut recv,
        ..
    } = ScriptedCallerSession::new().await;
    // The peer keeps reading, and remembers the offers of the user's calls.
    let own_offers = Arc::new(Mutex::new(Vec::new()));
    let reader = tokio::spawn({
        let own_offers = Arc::clone(&own_offers);
        async move {
            while let Some(Ok(frame)) = recv.next().await {
                if let Ok(ScriptedControl::Hello { offer_id, .. }) =
                    ScriptedControl::read_from_buffer(&frame)
                {
                    own_offers.lock().unwrap().push(offer_id);
                }
            }
        }
    });

    for step in 0..STEPS {
        let offer_id = match random.below(3) {
            0 => 0x51a7_0000 + random.below(4),
            1 => random.next(),
            _ => {
                let own = own_offers.lock().unwrap();
                own.last().copied().unwrap_or(0x51a7_0000)
            }
        };
        let message = match random.below(14) {
            0 | 1 => Some(ScriptedControl::hello(offer_id)),
            2 | 3 => Some(ScriptedControl::hello_ack(offer_id)),
            4 => Some(ScriptedControl::Reject {
                offer_id,
                reason: ScriptedRejectReason::Declined,
            }),
            5 => Some(ScriptedControl::Busy { offer_id }),
            6 => Some(ScriptedControl::Goodbye {
                reason: random.below(6) as u32,
            }),
            7 => Some(ScriptedControl::Withdraw { offer_id }),
            8 => Some(ScriptedControl::Chat {
                text: format!("Schritt {step} — ça va ?"),
                attachments: vec![],
            }),
            9 => Some(ScriptedControl::KeepAlive),
            10 => {
                let no_message_has_this_tag = tokio_util::bytes::Bytes::from_static(&[0xff; 4]);
                send.send(no_message_has_this_tag).await.unwrap();
                None
            }
            _ => None,
        };
        if let Some(message) = message {
            send_scripted_control(&mut send, message).await;
        }
        match random.below(12) {
            0 | 1 => _ = app.telepathy.start_call(&peer).await,
            2 => app.telepathy.end_call().await,
            3 | 4 => prompts.accept(),
            _ => {}
        }
        if random.below(4) == 0 {
            sleep(Duration::from_millis(random.below(8))).await;
        }
    }

    // The peer is silent from here on. A prompt may still open for what it sent last, and
    // an accept from above may answer it.
    let idle = || slot_state(&app) == CallSlotState::Idle;
    let settle_by = Instant::now() + HELLO_TIMEOUT + CALLER_OFFER_MARGIN + DEADLINE_SLACK;
    loop {
        app.telepathy.end_call().await;
        if holds_within(|| !idle(), Duration::from_millis(600)).await {
            assert!(
                Instant::now() < settle_by,
                "seed {seed}: the call slot is still {:?} after the user hung up",
                slot_state(&app)
            );
        } else {
            break;
        }
    }

    let offers_before = own_offers.lock().unwrap().len();
    app.telepathy.start_call(&peer).await.unwrap();
    let offered = || own_offers.lock().unwrap().len() > offers_before;
    assert!(
        holds_within(offered, Duration::from_secs(5)).await,
        "seed {seed}: the session no longer carries the user's offer"
    );
    let offer_id = *own_offers.lock().unwrap().last().unwrap();
    send_scripted_control(&mut send, ScriptedControl::hello_ack(offer_id)).await;
    let active = || slot_state(&app) == CallSlotState::ActiveDirect;
    assert!(
        holds_within(active, Duration::from_secs(5)).await,
        "seed {seed}: the answered call did not start: {:?}",
        slot_state(&app)
    );
    app.telepathy.end_call().await;
    assert!(holds_within(idle, Duration::from_secs(5)).await);

    tokio::time::timeout(Duration::from_secs(10), app.telepathy.shutdown())
        .await
        .unwrap_or_else(|_| panic!("seed {seed}: shutdown did not finish"));
    endpoint.close().await;
    reader.abort();
}
