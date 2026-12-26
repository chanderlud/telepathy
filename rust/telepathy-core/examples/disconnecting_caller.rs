//! A browser-test peer that closes the transport during an incoming call's setup.

use bytes::Bytes;
use futures_util::SinkExt;
use iroh::address_lookup::PkarrPublisher;
use iroh::endpoint::presets;
use iroh::{Endpoint, RelayMap, RelayMode, SecretKey};
use speedy::Writable;
use std::io;
use std::sync::Arc;
use tokio_util::codec::{FramedWrite, LengthDelimitedCodec};

// The test peer only sends these two messages from the session control protocol.
#[derive(Writable)]
enum Control {
    #[speedy(tag = 0)]
    Hello {
        ringtone: Option<Vec<u8>>,
        sample_rate: u32,
        codec_enabled: bool,
        vbr: bool,
        residual_bits: f64,
        room_hash: Option<u64>,
        offer_id: u64,
    },
    #[speedy(tag = 6)]
    KeepAlive,
}

fn read_command(expected: &str) {
    let mut line = String::new();
    io::stdin().read_line(&mut line).expect("read test command");
    assert_eq!(line.trim(), expected);
}

#[tokio::main(worker_threads = 2)]
async fn main() {
    let mut args = std::env::args().skip(1);
    let relay = args.next().expect("test relay URL");
    let pkarr = args.next().expect("test PKARR URL").parse().unwrap();
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768];
    let endpoint = Endpoint::builder(presets::Empty)
        .secret_key(SecretKey::generate())
        .crypto_provider(Arc::new(provider))
        .alpns(vec![b"telepathy/session/3".to_vec()])
        .relay_mode(RelayMode::Custom(
            RelayMap::try_from_iter([relay.as_str()]).unwrap(),
        ))
        .address_lookup(PkarrPublisher::builder(pkarr))
        .clear_ip_transports()
        .bind()
        .await
        .expect("bind scripted caller");
    println!("{}", endpoint.id());

    let connection = endpoint.accept().await.unwrap().await.unwrap();
    let (send, _recv) = connection.accept_bi().await.expect("open control stream");
    let codec = LengthDelimitedCodec::builder()
        .length_field_type::<u64>()
        .new_codec();
    let mut send = FramedWrite::new(send, codec);
    send.send(Bytes::from(Control::KeepAlive.write_to_vec().unwrap()))
        .await
        .unwrap();

    read_command("call");
    let offer = Control::Hello {
        ringtone: None,
        sample_rate: 48_000,
        codec_enabled: true,
        vbr: true,
        residual_bits: 5.0,
        room_hash: None,
        offer_id: 1,
    };
    send.send(Bytes::from(offer.write_to_vec().unwrap()))
        .await
        .expect("send call offer");

    read_command("disconnect");
    endpoint.close().await;
}
