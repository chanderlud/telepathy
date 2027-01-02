use super::PROMPTLY;
use crate::harness::{
    CallbackSpec, ClientHarness, EventLog, RecordingOutput, ScriptedControl, ScriptedPeer,
    build_client_with, init_test_tracing, observe, shared_relay_map,
};
use iroh::SecretKey;
use telepathy_audio::FRAME_SIZE;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput};
use telepathy_audio::sea::{EncoderSettings, SeaDecoder, SeaEncoder, SeaFileHeader};
use telepathy_core::types::{CodecConfig, Contact, ReceivedChat, SessionStatus};
use tokio::time::timeout;
use tokio_util::bytes::{BufMut, Bytes, BytesMut};

const SAMPLE_RATE: u32 = 48_000;
const PCM: u8 = 0;
const SEA: u8 = 1;

type Host = MockAudioHost<MockAudioInput, RecordingOutput>;

struct LiveCall {
    app: ClientHarness<Host>,
    peer: ScriptedPeer,
    playback: RecordingOutput,
    received_chat: EventLog<String>,
}

impl LiveCall {
    async fn start() -> Self {
        init_test_tracing();
        let relay = shared_relay_map();
        let app_key = SecretKey::generate();
        let app_id = app_key.public();
        let peer_key = SecretKey::generate();
        let peer_id = peer_key.public();
        let contact = Contact::new("Maëlle Dubois".into(), peer_id.to_string()).unwrap();
        let playback = RecordingOutput::default();
        let received_chat = EventLog::default();
        let app = build_client_with(
            relay,
            app_key,
            vec![contact.clone()],
            &CodecConfig::new(false, false, 6.0),
            MockAudioHost::new(
                MockAudioInput::new(SAMPLE_RATE),
                SAMPLE_RATE,
                playback.clone(),
                SAMPLE_RATE,
            ),
            Default::default(),
            CallbackSpec {
                message_received: Some(observe({
                    let received_chat = received_chat.clone();
                    move |message: ReceivedChat| {
                        received_chat.record(message.text);
                        Box::pin(async {})
                    }
                })),
                ..Default::default()
            },
        )
        .await;
        app.telepathy.set_denoise(false);
        let mut peer = ScriptedPeer::dial(relay, peer_key, app_id).await;
        app.session_status_probe
            .wait_for(
                peer_id.as_bytes(),
                SessionStatus::Connected {
                    relayed: false,
                    remote_address: String::new(),
                },
            )
            .await;
        app.telepathy.start_call(&contact).await.unwrap();
        let ScriptedControl::Hello {
            offer_id,
            sample_rate: 48_000,
            codec_enabled: false,
            vbr: false,
            residual_bits: 6.0,
            ..
        } = peer.next_control().await
        else {
            panic!("the app offered PCM at 48 kHz");
        };
        peer.send(ScriptedControl::HelloAck {
            offer_id,
            sample_rate: SAMPLE_RATE,
            codec_enabled: false,
            vbr: false,
            residual_bits: 8.0,
        })
        .await;
        wait_for_audio(&peer, None).await;
        Self {
            app,
            peer,
            playback,
            received_chat,
        }
    }

    async fn local_config(&mut self, enabled: bool, vbr: bool, bits: f32) {
        self.app
            .telepathy
            .set_codec_config(CodecConfig::new(enabled, vbr, bits));
        assert_eq!(
            self.peer.next_control().await,
            audio_config(enabled, vbr, bits.into())
        );
    }

    async fn after_peer_config(&mut self, message: &str) {
        let next = self.received_chat.len() + 1;
        self.peer
            .send(ScriptedControl::Chat {
                text: message.into(),
                attachments: Vec::new(),
            })
            .await;
        assert!(self.received_chat.wait_for_len(next).await);
        assert_eq!(self.received_chat.snapshot().last().unwrap(), message);
    }
}

fn audio_config(codec_enabled: bool, vbr: bool, residual_bits: f64) -> ScriptedControl {
    ScriptedControl::AudioConfig {
        codec_enabled,
        vbr,
        residual_bits,
    }
}

fn sea_chunk(vbr: bool, residual_bits: f32, samples: [i16; FRAME_SIZE]) -> BytesMut {
    let mut encoder = SeaEncoder::new(
        1,
        SAMPLE_RATE,
        EncoderSettings {
            vbr,
            residual_bits,
            ..Default::default()
        },
    )
    .unwrap();
    let mut frame = BytesMut::new();
    encoder.encode_frame(samples, &mut frame).unwrap();
    frame
}

async fn wait_for_audio(peer: &ScriptedPeer, codec: Option<(bool, f32)>) {
    let (tag, kind, len) = match codec {
        Some((vbr, bits)) => (
            SEA,
            if vbr { 2 } else { 1 },
            sea_chunk(vbr, bits, [0; FRAME_SIZE]).len(),
        ),
        None => (PCM, 0, 2 * FRAME_SIZE),
    };
    timeout(PROMPTLY, async {
        loop {
            let packet = peer.next_sound().await;
            let Some((&actual_tag, chunk)) = packet[4..].split_first() else {
                panic!("audio datagram has a frame tag after its sequence number");
            };
            assert!(matches!(actual_tag, PCM | SEA), "audio tag {actual_tag}");
            if actual_tag == tag && chunk.len() == len && (tag == PCM || chunk[0] == kind) {
                break;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("expected audio codec {codec:?}, tag {tag}, and {len} bytes"));
}

fn audio_packet(seq: u32, tag: u8, payload: &[u8]) -> Bytes {
    let mut packet = BytesMut::with_capacity(5 + payload.len());
    packet.put_u32(seq);
    packet.put_u8(tag);
    packet.extend_from_slice(payload);
    packet.freeze()
}

#[tokio::test(flavor = "multi_thread")]
async fn either_peer_can_change_the_live_codec_and_lower_the_bits() {
    let mut call = LiveCall::start().await;

    call.local_config(true, false, 6.0).await;
    wait_for_audio(&call.peer, Some((false, 6.0))).await;

    call.peer.send(audio_config(false, true, 4.0)).await;
    wait_for_audio(&call.peer, Some((true, 4.0))).await;

    call.local_config(false, true, 3.0).await;
    wait_for_audio(&call.peer, None).await;

    call.peer.send(audio_config(true, false, 7.0)).await;
    wait_for_audio(&call.peer, Some((true, 3.0))).await;

    call.local_config(false, false, 3.0).await;
    wait_for_audio(&call.peer, Some((false, 3.0))).await;

    call.peer.send(audio_config(false, false, 8.0)).await;
    wait_for_audio(&call.peer, None).await;
    call.app.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_peer_codec_updates_keep_the_last_valid_config() {
    let mut call = LiveCall::start().await;

    for bits in [f64::NAN, f64::INFINITY, 1.5, 8.5] {
        call.peer.send(audio_config(true, true, bits)).await;
        call.after_peer_config(&format!("Toujours là après {bits} ?"))
            .await;
        timeout(PROMPTLY, async {
            for _ in 0..10 {
                let packet = call.peer.next_sound().await;
                assert_eq!(packet.len(), 5 + 2 * FRAME_SIZE, "residual bits {bits}");
                assert_eq!(packet[4], PCM, "residual bits {bits}");
            }
        })
        .await
        .expect("PCM continues after the invalid update");
    }

    call.peer.send(audio_config(true, true, 4.0)).await;
    wait_for_audio(&call.peer, Some((true, 4.0))).await;
    call.app.telepathy.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_call_plays_each_packet_by_its_tag_across_a_codec_update() {
    let mut call = LiveCall::start().await;
    call.app.telepathy.set_output_volume(0.0).unwrap();
    let pcm = 8192_i16.to_le_bytes().repeat(FRAME_SIZE);
    call.peer.send_datagram(audio_packet(0, PCM, &pcm)).await;
    call.playback.wait_for_frames(1).await;
    assert_eq!(call.playback.frames(), [1024]);

    call.peer.send(audio_config(true, true, 4.0)).await;
    wait_for_audio(&call.peer, Some((true, 4.0))).await;
    let chunk = sea_chunk(true, 4.0, [16_384; FRAME_SIZE]);
    let mut decoder = SeaDecoder::new(SeaFileHeader {
        version: 1,
        channels: 1,
        chunk_size: chunk.len() as u16,
        frames_per_chunk: FRAME_SIZE as u16,
        sample_rate: SAMPLE_RATE,
    })
    .unwrap();
    let mut decoded = [0; FRAME_SIZE];
    decoder.decode_frame(&chunk, &mut decoded).unwrap();
    let sea_sample = (f32::from(decoded[0]) / f32::from(i16::MAX) * 4096.0).round() as usize;
    assert_ne!(sea_sample, 1024);

    // The old five-byte keepalive puts the tag before the next sequence floor.
    call.peer
        .send_datagram(Bytes::from_static(&[1, 0, 0, 0, 4]))
        .await;
    call.peer.send_datagram(audio_packet(1, PCM, &pcm)).await;
    call.peer.send_datagram(audio_packet(4, SEA, &chunk)).await;
    call.peer.send_datagram(audio_packet(5, PCM, &pcm)).await;
    call.playback.wait_for_frames(3).await;
    assert_eq!(call.playback.frames(), [1024, sea_sample, 1024]);
    call.app.telepathy.shutdown().await;
}
