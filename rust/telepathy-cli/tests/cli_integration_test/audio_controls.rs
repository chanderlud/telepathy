//! What the audio settings change. The CLI runs an audio test with a microphone that
//! numbers its frames and a speaker that records the numbers it plays: frame n has the
//! level n / 4096, so a gain of two plays 2n, and a threshold drops the frames below it.
//! The codec is lossy, and the first frame after a gap can be off by a few numbers.

use crate::harness::{COMMAND_BOUND, Cli, STARTUP_BOUND};
use base64::Engine;
use serde_json::{Value, json};
use std::ops::RangeInclusive;
use std::process::Command;
use std::time::Instant;

/// Twice the level, as near as a decibel value gets to it.
const DOUBLE: f64 = 6.0206;
/// Between the levels of frames 99 and 100.
const THRESHOLD: f64 = 58.0;

/// What an audio test played and reported.
#[derive(Default)]
struct Heard {
    frames: Vec<u64>,
    /// The input and the output level of each statistics line.
    levels: Vec<(f64, f64)>,
}

impl Heard {
    fn any_in(&self, frames: RangeInclusive<u64>) -> bool {
        self.frames.iter().any(|frame| frames.contains(frame))
    }
}

fn capturing_cli() -> Cli {
    let mut command = Command::new(env!("CARGO_BIN_EXE_telepathy-cli"));
    command.arg("--capture-audio-frame-indices");
    let mut cli = Cli::from_command(command);
    cli.bring_to_active();
    cli
}

fn set(cli: &mut Cli, command: &str, value: Value) {
    cli.command_ok(json!({"id": command, "cmd": command, "args": {"value": value}}));
}

fn start_audio_test(cli: &mut Cli) {
    cli.command_ok(json!({"id": "audio-test", "cmd": "audio_test"}));
}

/// Reads statistics and played frames until `enough` holds.
fn listen(cli: &mut Cli, enough: impl Fn(&Heard) -> bool) -> Heard {
    let deadline = Instant::now() + STARTUP_BOUND;
    let mut heard = Heard::default();
    while !enough(&heard) {
        assert!(
            Instant::now() < deadline,
            "the audio test played {:?} with the levels {:?}",
            heard.frames,
            heard.levels
        );
        let sample = cli.wait_for("the next statistics", COMMAND_BOUND, |line| {
            line["type"] == "statistics"
        });
        heard.levels.push((
            sample["input_level"].as_f64().expect("an input level"),
            sample["output_level"].as_f64().expect("an output level"),
        ));
        cli.send(json!({"id": "played", "cmd": "drain_audio_frame_indices"}));
        let played = cli.wait_for("the played frames", COMMAND_BOUND, |line| {
            line["kind"] == "result" && line["id"] == "played"
        });
        let frames = played["data"]["indices"].as_array().expect("frame numbers");
        heard
            .frames
            .extend(frames.iter().map(|frame| frame.as_u64().expect("a number")));
    }
    heard
}

fn end_audio_test(cli: &mut Cli) -> Value {
    cli.send(json!({"id": "end", "cmd": "end_call"}));
    cli.wait_for("the end of the audio test", COMMAND_BOUND, |line| {
        line["type"] == "audio_test_result"
    })
}

#[test]
fn an_audio_test_plays_the_frames_of_the_microphone_in_order() {
    let mut cli = capturing_cli();
    start_audio_test(&mut cli);

    let heard = listen(&mut cli, |heard| heard.frames.len() >= 50);

    assert!(
        heard.frames.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "played {:?}",
        heard.frames
    );
    assert!(
        heard
            .levels
            .iter()
            .any(|(input, output)| *input > 0.0 && *output > 0.0),
        "levels {:?}",
        heard.levels
    );
    assert_eq!(end_audio_test(&mut cli)["ok"], true);
}

#[test]
fn a_muted_microphone_sends_no_frame_until_it_is_unmuted() {
    let mut cli = capturing_cli();
    set(&mut cli, "set_muted", json!(true));
    start_audio_test(&mut cli);

    let muted = listen(&mut cli, |heard| heard.levels.len() >= 10);
    set(&mut cli, "set_muted", json!(false));
    let unmuted = listen(&mut cli, |heard| heard.frames.len() >= 20);

    assert_eq!(muted.frames, [] as [u64; 0]);
    assert!(
        muted.levels.iter().all(|levels| *levels == (0.0, 0.0)),
        "levels while muted {:?}",
        muted.levels
    );
    assert!(unmuted.levels.iter().any(|(input, _)| *input > 0.0));
}

#[test]
fn a_deafened_speaker_plays_no_frame_while_the_microphone_is_still_heard() {
    let mut cli = capturing_cli();
    set(&mut cli, "set_deafened", json!(true));
    start_audio_test(&mut cli);

    let deafened = listen(&mut cli, |heard| heard.levels.len() >= 10);
    set(&mut cli, "set_deafened", json!(false));
    let undeafened = listen(&mut cli, |heard| heard.frames.len() >= 20);

    assert_eq!(deafened.frames, [] as [u64; 0]);
    assert!(
        deafened.levels.iter().any(|(input, _)| *input > 0.0)
            && deafened.levels.iter().all(|(_, output)| *output == 0.0),
        "levels while deafened {:?}",
        deafened.levels
    );
    assert!(undeafened.levels.iter().any(|(_, output)| *output > 0.0));
}

/// The first forty quiet frames pass, because a short silence is not cut.
#[test]
fn the_threshold_drops_the_frames_below_it() {
    let mut cli = capturing_cli();
    set(&mut cli, "set_rms_threshold_db", json!(THRESHOLD));
    start_audio_test(&mut cli);

    let heard = listen(&mut cli, |heard| heard.any_in(120..=u64::MAX));

    assert!(
        heard.any_in(30..=40) && !heard.any_in(45..=90) && heard.any_in(105..=115),
        "played {:?}",
        heard.frames
    );
}

#[test]
fn the_input_volume_is_applied_before_the_threshold() {
    let mut cli = capturing_cli();
    set(&mut cli, "set_rms_threshold_db", json!(THRESHOLD));
    set(&mut cli, "set_input_volume_db", json!(DOUBLE));
    start_audio_test(&mut cli);

    let heard = listen(&mut cli, |heard| heard.any_in(130..=u64::MAX));

    // Frames 41 to 49 are below the threshold at twice their level, and would play as 82
    // to 98.
    assert!(
        heard.any_in(70..=80) && !heard.any_in(84..=92) && heard.any_in(104..=120),
        "played {:?}",
        heard.frames
    );
}

#[test]
fn the_output_volume_is_applied_after_the_threshold() {
    let mut cli = capturing_cli();
    set(&mut cli, "set_rms_threshold_db", json!(THRESHOLD));
    set(&mut cli, "set_output_volume_db", json!(DOUBLE));
    start_audio_test(&mut cli);

    let heard = listen(&mut cli, |heard| heard.any_in(230..=u64::MAX));

    // Frames 41 to 99 are below the threshold, and would play as 82 to 198.
    assert!(
        heard.any_in(70..=80) && !heard.any_in(84..=180) && heard.any_in(204..=220),
        "played {:?}",
        heard.frames
    );
}

#[test]
fn noise_suppression_takes_the_constant_level_out_of_the_frames() {
    let mut cli = capturing_cli();
    set(&mut cli, "set_denoise", json!(true));
    start_audio_test(&mut cli);

    let heard = listen(&mut cli, |heard| heard.frames.len() >= 100);

    assert!(
        heard.frames.iter().all(|frame| *frame < 20),
        "played {:?}",
        heard.frames
    );
}

#[test]
fn efficiency_mode_reports_statistics_less_often() {
    let samples_for_200_frames = |efficient: bool| {
        let mut cli = capturing_cli();
        set(&mut cli, "set_efficiency_mode", json!(efficient));
        start_audio_test(&mut cli);
        listen(&mut cli, |heard| heard.frames.len() >= 200)
            .levels
            .len()
    };

    let (often, seldom) = (samples_for_200_frames(false), samples_for_200_frames(true));

    // Ten samples a second against two.
    assert!(often >= 3 * seldom, "{often} samples against {seldom}");
}

#[test]
fn an_audio_test_opens_the_devices_that_were_chosen() {
    let mut cli = capturing_cli();
    for (command, device, refusal) in [
        (
            "set_input_device",
            "Mikrofon vorn",
            "input device not found: Mikrofon vorn",
        ),
        (
            "set_output_device",
            "Küchenlautsprecher",
            "output device not found: Küchenlautsprecher",
        ),
    ] {
        cli.command_ok(json!({"id": command, "cmd": command, "args": {"id": device}}));
        start_audio_test(&mut cli);
        let result = cli.wait_for("the refused device", COMMAND_BOUND, |line| {
            line["type"] == "audio_test_result"
        });
        assert_eq!(result["ok"], false, "{command}: {result}");
        let error = result["error"].as_str().expect("an error");
        assert!(error.contains(refusal), "{command}: {error}");
        // Back to the default device.
        cli.command_ok(json!({"id": command, "cmd": command, "args": {"id": null}}));
    }

    // The one device the test host lists.
    for command in ["set_input_device", "set_output_device"] {
        cli.command_ok(json!({"id": command, "cmd": command, "args": {"id": "mock"}}));
    }
    start_audio_test(&mut cli);
    let heard = listen(&mut cli, |heard| heard.frames.len() >= 10);
    assert!(heard.any_in(1..=10), "played {:?}", heard.frames);
    assert_eq!(end_audio_test(&mut cli)["ok"], true);
}

#[test]
fn audio_settings_refuse_a_value_of_the_wrong_kind() {
    let mut cli = Cli::spawn();
    cli.wait_for_ready();
    let refused = [
        ("set_muted", json!({"value": 1})),
        ("set_deafened", json!({"value": "on"})),
        ("set_denoise", json!({})),
        ("set_efficiency_mode", json!({"value": null})),
        ("set_play_custom_ringtones", json!({"value": "yes"})),
        ("set_input_volume_db", json!({"value": 1e39})),
        ("set_output_volume_db", json!({"value": "loud"})),
        ("set_rms_threshold_db", json!({"value": true})),
        ("set_input_device", json!({"id": 7})),
        ("set_output_device", json!({"id": ["Küchenlautsprecher"]})),
    ];

    for (command, args) in &refused {
        cli.send(json!({"id": command, "cmd": command, "args": args}));
        let ack = cli.wait_for_ack(command, COMMAND_BOUND);
        assert_eq!(ack["ok"], false, "{command} took {args}");
        assert!(
            ack["error"]
                .as_str()
                .is_some_and(|error| error.contains("invalid command")),
            "{command}: {ack}"
        );
    }
    cli.shutdown();
}

#[test]
fn session_and_call_commands_refuse_a_contact_they_do_not_know() {
    let mut cli = Cli::spawn();
    cli.wait_for_ready();

    for command in ["start_session", "stop_session", "start_call"] {
        cli.send(json!({"id": command, "cmd": command, "args": {"contact_id": "Zoë"}}));
        let ack = cli.wait_for_ack(command, COMMAND_BOUND);
        assert_eq!(
            (ack["ok"].clone(), ack["error"].clone()),
            (json!(false), json!("unknown contact_id: Zoë")),
            "{command}"
        );
    }
    cli.shutdown();
}
#[test]
fn a_ringtone_is_the_base64_of_a_sound_the_app_can_play() {
    let mut cli = Cli::spawn();
    cli.wait_for_ready();
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let sound = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/sounds/mute.sea"
    ))
    .expect("a sound of the app");

    let ringtone = |cli: &mut Cli, data: Value| {
        cli.send(
            json!({"id": "ringtone", "cmd": "set_custom_ringtone", "args": {"data_b64": data}}),
        );
        cli.wait_for_ack("ringtone", COMMAND_BOUND)
    };
    let not_base64 = ringtone(&mut cli, json!("Klingelton für Zoë.sea"));
    let no_sound = ringtone(
        &mut cli,
        json!(encode("RIFF, WAVE and nothing else".as_bytes())),
    );
    let cut_short = ringtone(&mut cli, json!(encode(&sound[..14])));
    let whole = ringtone(&mut cli, json!(encode(&sound)));
    let none = ringtone(&mut cli, Value::Null);

    assert!(
        not_base64["error"]
            .as_str()
            .is_some_and(|error| error.starts_with("invalid base64 ringtone")),
        "{not_base64}"
    );
    for refused in [&no_sound, &cut_short] {
        assert!(
            refused["ok"] == false
                && refused["error"]
                    .as_str()
                    .is_some_and(|error| !error.is_empty()),
            "{refused}"
        );
    }
    assert_eq!(
        (whole["ok"].clone(), none["ok"].clone()),
        (json!(true), json!(true))
    );
    cli.shutdown();
}
