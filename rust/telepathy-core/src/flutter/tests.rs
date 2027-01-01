use super::peer_ids::generate_keys;
use super::*;
use crate::engine::call::slot::{
    CallSlotState, IncomingClaim, PromptOffer, PromptOutcome, StartedCall,
};
use crate::player::SoundPlayer;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use telepathy_audio::dsp::db_to_multiplier;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::Instant;

/// Settings that keep the endpoint on this machine.
fn loopback() -> NetworkSettings {
    NetworkSettings {
        bind_addresses: vec!["127.0.0.1".into()],
        relays: Some(Vec::new()),
        pkarr_relay: Some("http://127.0.0.1:1/".into()),
        ..Default::default()
    }
}

fn telepathy(settings: NetworkSettings) -> (Telepathy, UnboundedReceiver<CoreEvent>) {
    let (events, observed) = unbounded_channel();
    let telepathy = Telepathy::new(
        SoundPlayer::new(0.0).host(),
        settings,
        &ScreenshareConfig::default(),
        &Overlay::default(),
        CodecConfig::default(),
        move |event| {
            let _ = events.send(event);
            Box::pin(async { Ok(()) })
        },
    );
    (telepathy, observed)
}

fn contact() -> Contact {
    let (peer_id, _) = generate_keys();
    Contact::new("Mirela Pană".into(), peer_id).unwrap()
}

/// The switches have the same type, so one that is connected to another's control compiles.
#[tokio::test]
async fn every_audio_setting_reaches_its_own_control() {
    type Switch<'a> = (fn(&Telepathy, bool), &'a AtomicBool);
    let (telepathy, _events) = telepathy(loopback());
    let audio = &telepathy.handle.audio;
    let switches: [Switch; 6] = [
        (Telepathy::set_deafened, &audio.deafened),
        (Telepathy::set_muted, &audio.muted),
        (Telepathy::set_denoise, &audio.denoise),
        (
            Telepathy::set_play_custom_ringtones,
            &audio.play_custom_ringtones,
        ),
        (Telepathy::set_efficiency_mode, &audio.efficiency_mode),
        (
            |telepathy, paused| {
                if paused {
                    telepathy.pause_statistics();
                } else {
                    telepathy.resume_statistics();
                }
            },
            &audio.statistics_paused,
        ),
    ];
    let on = || switches.map(|(_, control)| control.load(Relaxed));
    for (index, (switch, _)) in switches.iter().enumerate() {
        switch(&telepathy, true);
        assert_eq!(on(), std::array::from_fn(|other| other == index));
        switch(&telepathy, false);
        assert_eq!(on(), [false; 6]);
    }

    telepathy
        .set_input_device(Some("Mikrofon".into()))
        .await
        .unwrap();
    telepathy
        .set_output_device(Some("Kopfhörer".into()))
        .await
        .unwrap();
    assert_eq!(audio.input_device.lock().await.as_deref(), Some("Mikrofon"));
    assert_eq!(
        audio.output_device.lock().await.as_deref(),
        Some("Kopfhörer")
    );

    telepathy.set_codec_config(CodecConfig::new(true, true, 5.0));
    assert_eq!(audio.codec_config(), CodecConfig::new(true, true, 5.0));

    telepathy.set_rms_threshold(-40.0);
    telepathy.set_input_volume(6.0);
    let mut contact = contact();
    contact.set_output_volume(3.0);
    telepathy.set_output_volume(-9.0).unwrap();
    telepathy.set_contact_output_volume(&contact).unwrap();
    let contact_volume = audio.output_volume_for_peer(contact.peer_id).unwrap();
    for (control, decibel) in [
        (audio.get_rms_threshold(), -40.0),
        (audio.get_input_volume(), 6.0),
        (&contact_volume, -6.0),
    ] {
        assert_eq!(control.load(Relaxed), db_to_multiplier(decibel));
    }
}

/// The call slot stands in for the sessions that would ring or call.
#[tokio::test]
async fn an_answer_and_a_hang_up_reach_the_call_they_name() {
    let (telepathy, mut events) = telepathy(loopback());
    let slot = telepathy.handle.call_slot();
    let caller = contact().peer_id;
    let offer = PromptOffer {
        offer_id: 7,
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let session = uuid::Uuid::new_v4();
    let IncomingClaim::Prompting { outcome, .. } =
        slot.claim_incoming(caller, offer, session, &Default::default(), None)
    else {
        panic!("an idle slot asks the user");
    };
    let Some(CoreEvent::IncomingCall(prompt)) = events.recv().await else {
        panic!("the user is asked");
    };

    assert!(telepathy.answer_call(prompt.prompt_id, true));
    assert!(matches!(outcome.await, Ok(PromptOutcome::Accepted)));
    assert!(!telepathy.answer_call(prompt.prompt_id, true));
    telepathy.end_call(Some(prompt.prompt_id + 1)).await;
    assert_eq!(slot.current(), CallSlotState::PendingIncoming);
    telepathy.end_call(Some(prompt.prompt_id)).await;
    assert_eq!(slot.current(), CallSlotState::Idle);

    assert!(matches!(slot.start(caller), StartedCall::Placed(_)));
    telepathy.end_call(None).await;
    assert_eq!(slot.current(), CallSlotState::Idle);
}

#[tokio::test]
async fn contacts_and_identities_reach_the_runtime() {
    let (telepathy, _events) = telepathy(loopback());
    let runtime = &telepathy.handle.runtime;
    let [known, added, of_the_other_profile] = std::array::from_fn(|_| contact());
    let is_known = |contact: &Contact| runtime.contact(contact.peer_id).is_some();
    let (peer_id, key) = generate_keys();

    telepathy
        .set_identity(key, vec![known.clone()], Vec::new())
        .await
        .unwrap();
    assert_eq!(runtime.peer_id().await.to_string(), peer_id);
    telepathy.update_contact(&added);
    assert!(is_known(&known) && is_known(&added));
    telepathy.stop_session(&known).await;
    assert!(!is_known(&known) && is_known(&added));

    let (_, other_key) = generate_keys();
    let contacts = vec![of_the_other_profile.clone()];
    let mut switch = telepathy
        .prepare_identity_switch(other_key, contacts, Vec::new())
        .await
        .unwrap();
    assert!(
        switch.commit().await.is_err(),
        "the manager was never started"
    );
    assert!(is_known(&added) && !is_known(&of_the_other_profile));
}
