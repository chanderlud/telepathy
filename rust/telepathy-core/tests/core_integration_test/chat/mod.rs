mod between_calls;
mod large_attachments;
mod limits;

use crate::harness::{
    CallbackSpec, ClientHarness, DEFAULT_SAMPLE_RATE, EventLog, Observed, build_client_with,
    observe, shared_relay_map,
};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, ChatFile, CodecConfig, Contact, ReceivedChat};

/// The text and the named attachments of a received message.
type RecordedChat = (String, Vec<(String, Vec<u8>)>);

fn named<'a>(attachments: impl Iterator<Item = &'a ChatFile>) -> Vec<(String, Vec<u8>)> {
    attachments
        .map(|file| (file.name.clone(), file.data.clone()))
        .collect()
}

fn recorded(message: &ReceivedChat) -> RecordedChat {
    (message.text.clone(), named(message.attachments.iter()))
}

fn texts(received: &EventLog<RecordedChat>) -> Vec<String> {
    let received = received.snapshot().into_iter();
    received.map(|(text, _)| text).collect()
}

fn attachments(received: &EventLog<RecordedChat>) -> Vec<Vec<(String, Vec<u8>)>> {
    let received = received.snapshot().into_iter();
    received.map(|(_, attachments)| attachments).collect()
}

async fn build_chat_client(
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    call_states: Arc<Mutex<Vec<CallState>>>,
    on_message: impl Fn(ReceivedChat) -> Observed + Send + Sync + 'static,
) -> ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>> {
    let host = MockAudioHost::new(
        MockAudioInput::default(),
        DEFAULT_SAMPLE_RATE,
        MockAudioOutput,
        DEFAULT_SAMPLE_RATE,
    );
    let spec = CallbackSpec {
        message_received: Some(observe(on_message)),
        ..Default::default()
    };
    build_client_with(
        shared_relay_map(),
        identity,
        contacts,
        codec_config,
        host,
        call_states,
        spec,
    )
    .await
}

async fn build_chat_probed_client(
    identity: SecretKey,
    contacts: Vec<Contact>,
    codec_config: &CodecConfig,
    call_states: Arc<Mutex<Vec<CallState>>>,
    received: EventLog<RecordedChat>,
) -> ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>> {
    build_chat_client(
        identity,
        contacts,
        codec_config,
        call_states,
        move |message| {
            received.record(recorded(&message));
            Box::pin(async {})
        },
    )
    .await
}
