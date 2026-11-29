use super::*;
use crate::internal::TelepathyHandle;
use crate::internal::video::{VideoCodec, VideoMediaDescriptor, VideoSessionId};
use crate::native::NativeCallbacks;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};

#[tokio::test(flavor = "multi_thread")]
async fn incoming_share_and_queued_chat_both_progress_in_a_direct_call() {
    let server = iroh::Endpoint::builder(iroh::endpoint::presets::N0)
        .relay_mode(iroh::RelayMode::Disabled)
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let client = iroh::Endpoint::builder(iroh::endpoint::presets::N0)
        .relay_mode(iroh::RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    let (outbound, inbound) = tokio::join!(client.connect(server.addr(), ALPN), async {
        server.accept().await.unwrap().await
    });
    let outbound = outbound.unwrap();
    let contact = Contact::new("Marina".into(), client.id().to_string()).unwrap();
    let lookup_contact = contact.clone();
    let connected = Arc::new(Notify::new());
    let release_connected = Arc::new(Notify::new());
    let callbacks = NativeCallbacks::new(
        |_, _, response, _| response.send(true).unwrap(),
        move |_| {
            let contact = lookup_contact.clone();
            Box::pin(async move { Some(contact) })
        },
        {
            let connected = connected.clone();
            let release = release_connected.clone();
            move |state| {
                let connected = connected.clone();
                let release = release.clone();
                Box::pin(async move {
                    if matches!(state, CallState::Connected) {
                        connected.notify_one();
                        release.notified().await;
                    }
                })
            }
        },
        |_| Box::pin(async {}),
        |_| Box::pin(async { Vec::new() }),
        |_| Box::pin(async {}),
        |_| Box::pin(async {}),
        |_| Box::pin(async {}),
        |_| Box::pin(async {}),
    );
    let handle = TelepathyHandle::new(
        MockAudioHost::new(MockAudioInput::default(), 48_000, MockAudioOutput, 48_000),
        &NetworkConfig::default(),
        &ScreenshareConfig::default(),
        &Overlay::default(),
        &CodecConfig::new(false, false, 5.0),
        callbacks,
    );
    handle
        .set_identity(&server.secret_key().to_bytes())
        .await
        .unwrap();
    let inbound = inbound.unwrap();
    let session = handle
        .inner
        .initialize_session(client.id(), inbound.clone(), None, None);
    let remote = async {
        let (send, recv) = outbound.open_bi().await.unwrap();
        let frame = LengthDelimitedCodec::builder()
            .length_field_type::<u64>()
            .new_codec();
        let mut send = FramedWrite::new(send, frame.clone());
        let mut recv = FramedRead::new(recv, frame);
        write_message(
            &mut send,
            &ProtocolMessage::Hello {
                ringtone: None,
                audio_header: AudioHeader {
                    sample_rate: 48_000,
                    codec_enabled: false,
                    vbr: false,
                    residual_bits: 5.0,
                },
                room_hash: None,
            },
        )
        .await
        .unwrap();
        connected.notified().await;
        let stream_frames = inbound.stats().frame_rx.stream;
        let id = VideoSessionId::new();
        let offer = VideoControl::offer(
            id,
            VideoMediaDescriptor::display(VideoCodec::H264, 1280, 720),
        );
        write_message(&mut send, &ProtocolMessage::Video { control: offer })
            .await
            .unwrap();
        // Wait for QUIC to deliver the offer before resuming the local controller.
        while inbound.stats().frame_rx.stream == stream_frames {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }

        // Queue ordinary app sends while the frontend's Connected callback is pending.
        let capacity = handle.inner.session_states.read().await[&client.id()]
            .message_sender
            .max_capacity();
        for index in 0..capacity {
            let mut message =
                handle.build_chat(&contact, format!("Page {index} of the score"), vec![]);
            handle.send_chat(&mut message).await.unwrap();
        }
        release_connected.notify_one();

        let mut chat = Vec::new();
        let mut replied = false;
        timeout(Duration::from_secs(10), async {
            while !replied || chat.len() < capacity {
                match read_message(&mut recv).await.unwrap() {
                    ProtocolMessage::Video { control } => {
                        assert_eq!(control.session_id(), id);
                        assert!(matches!(
                            control,
                            VideoControl::Ready { .. } | VideoControl::Reject { .. }
                        ));
                        replied = true;
                    }
                    ProtocolMessage::Chat { text, .. } => chat.push(text),
                    ProtocolMessage::HelloAck { .. } | ProtocolMessage::KeepAlive => {}
                    other => panic!("unexpected call message {other:?}"),
                }
            }
        })
        .await
        .expect("video reply and queued chats must both reach the peer");
        assert_eq!(
            chat,
            (0..capacity)
                .map(|i| format!("Page {i} of the score"))
                .collect::<Vec<_>>()
        );
        handle.end_call().await;
        loop {
            if matches!(
                read_message(&mut recv).await.unwrap(),
                ProtocolMessage::Goodbye { .. }
            ) {
                break;
            }
        }
        outbound.close(VarInt::from_u32(0), b"call finished");
    };
    timeout(Duration::from_secs(25), async {
        let (_finished_session, ()) = tokio::join!(session, remote);
    })
    .await
    .expect("direct call must complete");
    client.close().await;
    server.close().await;
}
