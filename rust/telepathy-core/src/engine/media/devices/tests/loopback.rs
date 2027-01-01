use crate::engine::Result;
use crate::engine::error::{AudioStreamDirection, AudioStreamError};
use crate::engine::media::devices::loopback;
use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

type Ending = fn(&mut TestedDevices);

/// Audio that reports a failure of the speaker when it is dropped.
struct ReportsWhenDropped(UnboundedSender<AudioStreamError>);

impl AsRef<[u8]> for ReportsWhenDropped {
    fn as_ref(&self) -> &[u8] {
        &[7; 960]
    }
}

impl Drop for ReportsWhenDropped {
    fn drop(&mut self) {
        self.0.send(speaker_failure()).unwrap();
    }
}

/// The devices' ends of the channels of an audio test.
struct TestedDevices {
    microphone: Option<kanal::AsyncSender<Bytes>>,
    speaker: Option<kanal::Receiver<Bytes>>,
    errors: Option<UnboundedSender<AudioStreamError>>,
    cancel: CancellationToken,
    end_test: Arc<Notify>,
}

impl TestedDevices {
    fn capture(&self, frame: Bytes) {
        let microphone = self.microphone.as_ref().unwrap();
        assert!(microphone.try_send(frame).unwrap());
    }

    fn report_failure(&self) {
        let errors = self.errors.as_ref().unwrap();
        errors.send(speaker_failure()).unwrap();
    }
}

fn speaker_failure() -> AudioStreamError {
    AudioStreamError::new(
        AudioStreamDirection::Output,
        "headphones unplugged".to_string(),
        Arc::default(),
    )
}

/// Plays one frame in an audio test, lets a device or the user end it and returns its
/// result.
async fn audio_test_ended_by(end: impl FnOnce(&mut TestedDevices)) -> Result<()> {
    let (microphone, input) = kanal::bounded_async(4);
    let (output, speaker) = kanal::bounded(4);
    let (errors, mut stream_errors) = unbounded_channel();
    let cancel = CancellationToken::new();
    let end_test = Arc::new(Notify::new());
    let mut devices = TestedDevices {
        microphone: Some(microphone),
        speaker: Some(speaker),
        errors: Some(errors),
        cancel: cancel.clone(),
        end_test: Arc::clone(&end_test),
    };
    let (input_route, changes) = tokio::sync::watch::channel(input);
    let (output_route, output) = tokio::sync::watch::channel(output);
    let input = super::super::InputRoute::new(changes);
    let mut test = std::pin::pin!(loopback(
        input,
        output,
        &cancel,
        &end_test,
        &mut stream_errors
    ));
    let frame = Bytes::from_static(&[1; 960]);
    devices.capture(frame.clone());
    assert!(futures_util::poll!(&mut test).is_pending());
    let played = devices.speaker.as_ref().unwrap().try_recv().unwrap();
    assert_eq!(played, Some(frame));

    end(&mut devices);
    if devices.microphone.is_none() {
        drop(input_route);
    }
    if devices.speaker.is_none() {
        drop(output_route);
    }
    tokio::time::timeout(Duration::from_secs(5), test)
        .await
        .expect("the audio test ends")
}

#[tokio::test]
async fn an_audio_test_ends_without_an_error_unless_a_stream_reported_one() {
    let endings: [(&str, Ending); 5] = [
        ("the user", |devices| devices.end_test.notify_one()),
        ("the teardown", |devices| devices.cancel.cancel()),
        ("the microphone", |devices| devices.microphone = None),
        ("the speaker", |devices| {
            devices.speaker = None;
            devices.capture(Bytes::from_static(&[2; 960]));
        }),
        ("the user when no stream can fail any more", |devices| {
            devices.errors = None;
            devices.end_test.notify_one();
        }),
    ];
    for (name, end) in endings {
        let result = audio_test_ended_by(end).await;
        assert!(result.is_ok(), "ended by {name}: {result:?}");
    }

    let error = audio_test_ended_by(|devices| {
        devices.report_failure();
        devices.end_test.notify_one();
    })
    .await
    .unwrap_err();
    assert!(
        error.to_string().contains("headphones unplugged"),
        "{error}"
    );
}

/// The speaker's thread can report its failure and close its queue just after the test
/// has looked for errors. Here that is the moment when the queue refuses a frame.
#[tokio::test]
async fn an_audio_test_reports_a_failure_that_it_notices_by_the_closed_speaker() {
    let error = audio_test_ended_by(|devices| {
        devices.speaker = None;
        let errors = devices.errors.take().unwrap();
        devices.capture(Bytes::from_owner(ReportsWhenDropped(errors)));
    })
    .await
    .unwrap_err();

    assert!(
        error.to_string().contains("headphones unplugged"),
        "{error}"
    );
}
