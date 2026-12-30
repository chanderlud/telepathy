use std::time::Duration;
use telepathy_audio::devices::{AudioHost, MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_audio::processor::{AudioInput, AudioOutput};

#[test]
fn mock_audio_input_emits_changing_non_silent_samples() {
    let mut input = MockAudioInput::new(1_000_000);
    let mut first = [0.0; 4];
    let mut second = [0.0; 4];

    let first_read = input.read_into(&mut first).unwrap();
    let second_read = input.read_into(&mut second).unwrap();

    assert_eq!(first_read, first.len());
    assert_eq!(second_read, second.len());
    assert!(first.iter().any(|sample| *sample != 0.0));
    assert!(second.iter().any(|sample| *sample != 0.0));
    assert_ne!(first, second);
}

#[test]
fn mock_audio_input_repeats_a_ramp_at_the_pace_of_its_rate() {
    let mut input = MockAudioInput::new(48_000);
    let mut samples = [0.0; 960];

    let started = std::time::Instant::now();
    input.read_into(&mut samples).unwrap();

    assert!(started.elapsed() >= Duration::from_millis(20));
    assert_eq!([samples[0], samples[95], samples[96]], [-0.25, 0.25, -0.25]);
    assert!((samples[19] + 0.15).abs() < 1e-6, "{}", samples[19]);
}

#[test]
fn mock_host_reports_its_rates_and_its_speaker_takes_everything() {
    let host = MockAudioHost::new(MockAudioInput::default(), 44_100, MockAudioOutput, 96_000);

    assert_eq!(host.input_sample_rate(None).unwrap(), 44_100);
    let (mut speaker, rate, ()) = host.open_output(None, None).unwrap();
    assert_eq!(rate, 96_000);
    assert!(!speaker.is_full());
    assert_eq!(speaker.write_samples(&[0.5; 480]).unwrap(), 0, "dropped");
}
