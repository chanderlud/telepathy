//! Capture settings that change before a direct call or room starts (MEDIA-03).

use super::device_switches::tone_devices::{
    HEADSET, HEADSET_RATE, TONE_HZ, ToneDevices, driver_entered, recording,
};
use crate::harness::*;
use iroh::SecretKey;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use telepathy_core::types::{CodecConfig, Contact};

/// What the caller changes while the callee's phone rings.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    None,
    HeadsetBeforeCall,
    HeadsetWhileRinging,
    DenoiseOffWhileRinging,
    SystemDefaultWhileRinging,
}

async fn direct_call_pitch(change: Change) {
    direct_call_pitch_with(change, HEADSET_RATE).await;
}

async fn direct_call_pitch_with(change: Change, headset_rate: u32) {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(false, false, 5.0);
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact_a = Contact::new("Amara Osei".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Søren Ødegård".into(), key_b.public().to_string()).unwrap();
    let microphones = ToneDevices {
        headset_rate,
        ..Default::default()
    };
    let listener = ToneDevices::default();
    let accept = PendingAcceptProbe::default();
    let caller = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        microphones.clone(),
        Default::default(),
    )
    .await;
    let callee = build_client_with_accept_probe(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        listener.clone(),
        Default::default(),
        accept.clone(),
    )
    .await;
    let headset = Some(HEADSET.to_string());
    if change == Change::HeadsetBeforeCall {
        caller
            .telepathy
            .set_input_device(headset.clone())
            .await
            .unwrap();
    }
    if change == Change::DenoiseOffWhileRinging {
        caller
            .telepathy
            .set_input_device(headset.clone())
            .await
            .unwrap();
        caller.telepathy.set_denoise(true);
    } else {
        caller.telepathy.set_denoise(false);
    }
    caller.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&caller, &contact_b, &callee, &contact_a).await;
    caller.telepathy.start_call(&contact_b).await.unwrap();
    accept.wait_opened().await;
    match change {
        Change::HeadsetWhileRinging => caller.telepathy.set_input_device(headset).await.unwrap(),
        Change::DenoiseOffWhileRinging => caller.telepathy.set_denoise(false),
        Change::SystemDefaultWhileRinging => microphones.headset_is_default.store(true, Relaxed),
        _ => {}
    }
    accept.accept();
    recording(&listener.speaker, 0)
        .await
        .expect_pitch(0, TONE_HZ)
        .await;
    let expected_device = match change {
        Change::None | Change::SystemDefaultWhileRinging => None,
        _ => Some(HEADSET.to_string()),
    };
    let expected_rate = if change == Change::None {
        DEFAULT_SAMPLE_RATE
    } else {
        headset_rate
    };
    assert_eq!(
        microphones.opened_inputs.snapshot(),
        [(expected_device, expected_rate)]
    );
    caller.telepathy.shutdown().await;
    callee.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_control_direct_call_without_a_change() {
    direct_call_pitch(Change::None).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_control_headset_selected_before_a_direct_call() {
    direct_call_pitch(Change::HeadsetBeforeCall).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_direct_call_headset_selected_while_ringing() {
    direct_call_pitch(Change::HeadsetWhileRinging).await;
}

/// AUDIOX-03: a peer refuses to play these rates, so they are not announced.
#[tokio::test(flavor = "multi_thread")]
async fn audiox_03_microphone_rates_that_a_peer_refuses_are_resampled() {
    for headset_rate in [8_000, 176_400, 192_000] {
        direct_call_pitch_with(Change::HeadsetBeforeCall, headset_rate).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_direct_call_noise_suppression_turned_off_while_ringing() {
    direct_call_pitch(Change::DenoiseOffWhileRinging).await;
}

async fn room_pitch(change: bool, denoise: bool) {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(true, true, 5.0);
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact_a = Contact::new("Amara Osei".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Søren Ødegård".into(), key_b.public().to_string()).unwrap();
    let room = sorted_room_members(&contact_a, &contact_b);
    let gate = OutputOpenGate::default();
    let microphones = ToneDevices {
        query_gate: Some(gate.clone()),
        ..Default::default()
    };
    let listener = ToneDevices::default();
    let speaker = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        microphones.clone(),
        Default::default(),
    )
    .await;
    let member = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        listener.clone(),
        Default::default(),
    )
    .await;
    speaker.telepathy.set_denoise(false);
    if denoise {
        speaker
            .telepathy
            .set_input_device(Some(HEADSET.to_string()))
            .await
            .unwrap();
    }
    speaker.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&speaker, &contact_b, &member, &contact_a).await;

    let speaker = Arc::new(speaker);
    let joining = {
        let (speaker, room) = (Arc::clone(&speaker), room.clone());
        tokio::spawn(async move { speaker.telepathy.join_room(room).await })
    };
    driver_entered(&gate).await;
    let mut selecting = Box::pin(
        speaker
            .telepathy
            .set_input_device(Some(HEADSET.to_string())),
    );
    if change && denoise {
        speaker.telepathy.set_denoise(true);
    }
    let selecting_while_querying = if change && !denoise {
        Some(futures_util::poll!(&mut selecting))
    } else {
        None
    };
    gate.release();
    if let Some(result) = selecting_while_querying {
        if result.is_pending() {
            selecting.await.unwrap();
        } else if let std::task::Poll::Ready(result) = result {
            result.unwrap();
        }
    } else {
        drop(selecting);
    }
    joining.await.unwrap().unwrap();
    member.telepathy.join_room(room).await.unwrap();
    recording(&listener.speaker, 0)
        .await
        .expect_pitch(0, TONE_HZ)
        .await;
    let queried_device = denoise.then(|| HEADSET.to_string());
    let queried_rate = if denoise {
        HEADSET_RATE
    } else {
        DEFAULT_SAMPLE_RATE
    };
    assert_eq!(
        microphones.queries.snapshot(),
        [(queried_device, queried_rate)]
    );
    let headset = change || denoise;
    assert_eq!(
        microphones.opened_inputs.snapshot().last(),
        Some(&(
            headset.then(|| HEADSET.to_string()),
            if headset {
                HEADSET_RATE
            } else {
                DEFAULT_SAMPLE_RATE
            }
        ))
    );
    speaker.telepathy.shutdown().await;
    member.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_direct_call_system_default_switched_while_ringing() {
    direct_call_pitch(Change::SystemDefaultWhileRinging).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_room_member_joins_after_the_settings_changed() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let codec = CodecConfig::new(false, false, 5.0);
    let (key_a, key_b) = (SecretKey::generate(), SecretKey::generate());
    let contact_a = Contact::new("Amara Osei".into(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Søren Ødegård".into(), key_b.public().to_string()).unwrap();
    let room = sorted_room_members(&contact_a, &contact_b);
    let microphones = ToneDevices {
        headset_pitch: 660.0,
        ..Default::default()
    };
    let listener = ToneDevices::default();
    let speaker = build_client(
        relay_map,
        key_a,
        vec![contact_b.clone()],
        &codec,
        microphones.clone(),
        Default::default(),
    )
    .await;
    let member = build_client(
        relay_map,
        key_b,
        vec![contact_a.clone()],
        &codec,
        listener.clone(),
        Default::default(),
    )
    .await;
    speaker.telepathy.set_denoise(false);
    speaker.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&speaker, &contact_b, &member, &contact_a).await;

    speaker.telepathy.join_room(room.clone()).await.unwrap();
    let headset = Some(HEADSET.to_string());
    speaker
        .telepathy
        .set_input_device(headset.clone())
        .await
        .unwrap();
    member.telepathy.join_room(room).await.unwrap();
    recording(&listener.speaker, 0)
        .await
        .expect_pitch(0, microphones.headset_pitch)
        .await;
    assert_eq!(
        microphones.opened_inputs.snapshot(),
        [(None, DEFAULT_SAMPLE_RATE), (headset, HEADSET_RATE)]
    );
    speaker.telepathy.shutdown().await;
    member.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_control_room_without_a_change() {
    room_pitch(false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_room_headset_selected_during_the_join() {
    room_pitch(true, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_control_room_headset_selected_before_the_join() {
    room_pitch(false, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn media_03_room_noise_suppression_turned_on_during_the_join() {
    room_pitch(true, true).await;
}
