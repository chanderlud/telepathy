use super::{AudioControls, check_ringtone};
use crate::engine::MAX_RINGTONE_LENGTH;
use crate::types::CodecConfig;
use iroh::SecretKey;
use std::sync::atomic::Ordering::Relaxed;
use telepathy_audio::dsp::db_to_multiplier;
use telepathy_audio::sea::encoder::MAX_VBR_EFFORT;

#[test]
fn new_initializes_input_multiplier_at_unity_gain() {
    let state = AudioControls::new(&CodecConfig::default());

    assert_eq!(state.get_input_volume().load(Relaxed), 1.0);
}

#[test]
fn an_audio_test_leaves_no_volume_behind() {
    let audio = std::sync::Arc::new(AudioControls::new(&CodecConfig::default()));
    for _ in 0..3 {
        let test = audio.register_audio_test().expect("no test is running");
        audio.output_volume_for_peer(test.peer()).unwrap();
    }

    assert!(audio.peer_output_volumes.lock().unwrap().is_empty());
}

#[test]
fn a_vbr_effort_past_the_highest_is_limited() {
    let past_the_highest = CodecConfig {
        vbr_effort: u8::MAX,
        ..CodecConfig::default()
    };

    let started_with = AudioControls::new(&past_the_highest);
    assert_eq!(started_with.codec_config().vbr_effort, MAX_VBR_EFFORT);

    let changed_later = AudioControls::new(&CodecConfig::default());
    changed_later.set_codec_config(past_the_highest);
    assert_eq!(changed_later.codec_config().vbr_effort, MAX_VBR_EFFORT);
}

#[test]
fn open_streams_follow_global_and_per_peer_volume_until_reset() {
    use crate::types::Contact;
    use iroh::SecretKey;
    use telepathy_audio::dsp::db_to_multiplier;

    let audio = AudioControls::new(&CodecConfig::default());
    let peer = SecretKey::generate().public();
    let other = SecretKey::generate().public();
    let contact = Contact::from_parts(
        uuid::Uuid::new_v4().to_string(),
        "Björk".into(),
        peer.to_string(),
        -3.0,
    )
    .unwrap();
    let stream = audio.output_volume_for_peer(peer).unwrap();
    let room_stream = audio.output_volume_for_peer(other).unwrap();
    audio.set_peer_output_volume(&contact).unwrap();
    assert_eq!(stream.load(Relaxed), db_to_multiplier(-3.0));
    audio.set_output_volume(-6.0).unwrap();
    assert_eq!(stream.load(Relaxed), db_to_multiplier(-9.0));
    assert_eq!(room_stream.load(Relaxed), db_to_multiplier(-6.0));

    audio.reset_peer_output_volume(&peer).unwrap();
    let replacement = audio.output_volume_for_peer(peer).unwrap();
    assert_eq!(replacement.load(Relaxed), db_to_multiplier(-6.0));
    audio.set_output_volume(-4.0).unwrap();
    assert_eq!(replacement.load(Relaxed), db_to_multiplier(-4.0));
    assert_eq!(room_stream.load(Relaxed), db_to_multiplier(-4.0));
    assert_eq!(stream.load(Relaxed), db_to_multiplier(-9.0));

    audio.set_peer_output_volume(&contact).unwrap();
    audio.reset_peer_output_volumes().unwrap();
    let after_reset = audio.output_volume_for_peer(peer).unwrap();
    assert_eq!(after_reset.load(Relaxed), db_to_multiplier(-4.0));
}

#[test]
fn the_volume_of_a_member_outlives_its_session() {
    let audio = AudioControls::new(&CodecConfig::default());
    let peer = SecretKey::generate().public();
    let stream = audio.output_volume_for_peer(peer).unwrap();
    assert_eq!(audio.member_volume(&peer).unwrap(), 0.0);

    audio.set_member_volume(peer, -9.0).unwrap();
    audio.set_output_volume(3.0).unwrap();
    assert_eq!(stream.load(Relaxed), db_to_multiplier(-6.0));

    audio.reset_peer_output_volume(&peer).unwrap();
    assert_eq!(audio.member_volume(&peer).unwrap(), -9.0);

    for (decibel, expected) in [(40.0, 15.0), (-40.0, -15.0), (f32::NAN, 0.0)] {
        audio.set_member_volume(peer, decibel).unwrap();
        assert_eq!(audio.member_volume(&peer).unwrap(), expected);
    }
}

#[test]
fn volumes_and_the_threshold_are_given_in_decibels() {
    let audio = AudioControls::new(&CodecConfig::default());

    audio.set_input_volume(20.0);
    audio.set_rms_threshold(-20.0);

    assert_eq!(audio.get_input_volume().load(Relaxed), 10.0);
    assert!((audio.get_rms_threshold().load(Relaxed) - 0.1).abs() < 1e-6);
}

#[test]
fn only_one_audio_test_is_registered_and_it_can_be_ended() {
    use futures_util::FutureExt;

    let audio = std::sync::Arc::new(AudioControls::default());
    assert!(!audio.end_audio_test());

    let test = audio.register_audio_test().expect("no test is running");
    assert!(audio.register_audio_test().is_none());
    assert!(test.end().notified().now_or_never().is_none());
    assert!(audio.end_audio_test());
    assert!(test.end().notified().now_or_never().is_some());

    drop(test);
    assert!(!audio.end_audio_test());
    assert!(audio.register_audio_test().is_some());
}

/// A SEA file with `chunks` silent chunks, padded to `len` bytes per chunk.
fn ringtone(chunks: usize, len: usize) -> Vec<u8> {
    let mut chunk = vec![0; len];
    // CBR, 4 bits per scale factor, 3 per sample, and 20 frames per scale factor.
    chunk[..4].copy_from_slice(&[1, 0x43, 20, 0x5A]);
    let mut file = b"seac\x01\x01".to_vec();
    file.extend_from_slice(&(len as u16).to_le_bytes());
    file.extend_from_slice(&480_u16.to_le_bytes());
    file.extend_from_slice(&48_000_u32.to_le_bytes());
    file.extend(chunk.repeat(chunks));
    file
}

#[test]
fn a_ringtone_no_contact_could_play_is_refused_and_the_old_one_stays() {
    const MINUTE: usize = 6_000;
    let audio = AudioControls::default();
    let longest = ringtone(MINUTE, 212);
    audio.set_custom_ringtone(Some(longest.clone())).unwrap();

    // Exactly at the size limit. The last chunk is cut in the padding after its audio.
    let mut largest = ringtone(101, MAX_RINGTONE_LENGTH / 100 - 100);
    largest.truncate(MAX_RINGTONE_LENGTH);
    assert_eq!(largest.len(), MAX_RINGTONE_LENGTH);
    assert!(check_ringtone(&largest).is_ok());

    for (name, refused, message) in [
        ("empty", Vec::new(), "invalid SEA file"),
        ("without audio", longest[..14].to_vec(), "no audio"),
        ("too long", ringtone(MINUTE + 1, 212), "too long"),
        ("too large", vec![0; MAX_RINGTONE_LENGTH + 1], "too large"),
    ] {
        let error = audio
            .set_custom_ringtone(Some(refused))
            .unwrap_err()
            .to_string();
        assert!(error.contains(message), "{name}: {error}");
        assert_eq!(audio.custom_ringtone(), Some(longest.clone()), "{name}");
    }

    audio.set_custom_ringtone(None).unwrap();
    assert_eq!(audio.custom_ringtone(), None);
}

/// Levels reach these setters from stored settings, so a broken one must not outlive
/// the next valid one.
#[test]
fn a_level_without_a_finite_gain_is_refused_and_leaves_no_trace() {
    use crate::types::Contact;
    use iroh::SecretKey;
    use telepathy_audio::dsp::db_to_multiplier;

    let audio = AudioControls::new(&CodecConfig::default());
    let peer = SecretKey::generate().public();
    let contact =
        Contact::from_parts(String::new(), "Björk".into(), peer.to_string(), -3.0).unwrap();
    audio.set_peer_output_volume(&contact).unwrap();
    let stream = audio.output_volume_for_peer(peer).unwrap();
    let levels = || {
        [
            audio.get_input_volume().load(Relaxed),
            audio.get_rms_threshold().load(Relaxed),
            stream.load(Relaxed),
        ]
    };
    let set = |decibel: f32| {
        audio.set_input_volume(decibel);
        audio.set_rms_threshold(decibel);
        audio.set_output_volume(decibel).unwrap();
    };
    set(-6.0);
    let before = levels();
    assert_eq!(before, [-6.0, -6.0, -9.0].map(db_to_multiplier));

    for refused in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        1_000.0,
    ] {
        set(refused);
        assert_eq!(levels(), before, "after {refused}");
    }

    // The lowest level is silence, and the contact's own volume survives it.
    set(f32::MIN);
    assert_eq!(levels(), [0.0; 3]);
    set(-4.0);
    assert_eq!(levels(), [-4.0, -4.0, -7.0].map(db_to_multiplier));
}
