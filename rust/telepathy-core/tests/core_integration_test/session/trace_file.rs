//! The trace file outlives the call and the chat, so it describes a message the
//! core did not expect without copying what the peer put in it.
//!
//! These tests install the production subscriber and change the working
//! directory. Both belong to the process, so they rely on nextest running each
//! test in its own.

use crate::common::{
    ClientHarness, DEFAULT_SAMPLE_RATE, build_client_with_lookup_contacts, shared_relay_map,
    wait_for_room_join_count,
};
use crate::scripted_peer::{ScriptedAttachment, ScriptedControl, ScriptedPeer};
use iroh::SecretKey;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CallState, CodecConfig, Contact};

const TRACE_DIRECTORY: &str = "telepathy-traces";
/// Far above a record's own fields and far below the payloads sent here.
const LONGEST_RECORD: usize = 2 * 1024;

/// A fresh directory, removed with whatever it holds when dropped.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("telepathy-trace-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        Self(dir)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A client that writes the production trace file and has a session with a
/// scripted peer.
struct TracedClient {
    client: ClientHarness<MockAudioHost<MockAudioInput, MockAudioOutput>>,
    states: Arc<Mutex<Vec<CallState>>>,
    id: String,
    peer: ScriptedPeer,
    peer_id: String,
    directory: ScratchDir,
}

impl TracedClient {
    async fn connected() -> Self {
        assert!(
            std::env::var_os("RUST_LOG").is_none(),
            "RUST_LOG would replace the production filter"
        );
        let directory = ScratchDir::new();
        std::env::set_current_dir(&directory.0).expect("enter the scratch directory");
        // The production panic hook reports to the trace alone, which would hide
        // this test's own assertion messages.
        let panic_hook = std::panic::take_hook();
        telepathy_core::flutter::logging::rust_set_up();
        std::panic::set_hook(panic_hook);

        let key = SecretKey::generate();
        let id = key.public();
        let peer_key = SecretKey::generate();
        let contact = Contact::new("Zoë Müller".into(), peer_key.public().to_string()).unwrap();
        let states = Arc::new(Mutex::new(Vec::new()));
        let client = build_client_with_lookup_contacts(
            shared_relay_map(),
            key,
            vec![contact.clone()],
            &CodecConfig::new(true, true, 5.0),
            MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                MockAudioOutput,
                DEFAULT_SAMPLE_RATE,
            ),
            states.clone(),
        )
        .await;
        let peer = ScriptedPeer::dial(shared_relay_map(), peer_key, id).await;
        let deadline = Instant::now() + Duration::from_secs(30);
        while client
            .telepathy
            .session_id(&contact.get_peer_id())
            .await
            .is_none()
        {
            assert!(Instant::now() < deadline, "the peer's session is admitted");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Self {
            client,
            states,
            id: id.to_string(),
            peer,
            peer_id: contact.peer_id(),
            directory,
        }
    }

    /// Waits for a complete record of `event` and returns the whole trace.
    async fn trace_with(&self, event: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let trace = read_trace(&self.directory.0.join(TRACE_DIRECTORY));
            if let Some(start) = trace.find(event)
                && trace[start..].contains('\n')
            {
                return trace;
            }
            assert!(Instant::now() < deadline, "no {event} record in the trace");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn finish(self) {
        self.peer.close();
        self.client.telepathy.shutdown().await;
    }
}

/// Everything the trace files in `directory` hold.
fn read_trace(directory: &Path) -> String {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return String::new();
    };
    entries
        .flatten()
        .map(|entry| std::fs::read_to_string(entry.path()).expect("read the trace file"))
        .collect()
}

fn longest_record(trace: &str) -> usize {
    trace.lines().map(str::len).max().unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_outside_a_call_is_traced_without_its_content() {
    let mut traced = TracedClient::connected().await;
    let data = vec![0xa5; 4096];

    traced
        .peer
        .send(ScriptedControl::Chat {
            text: "Treffpunkt: Kärntner Straße 12 🗝".repeat(64),
            attachments: vec![ScriptedAttachment {
                name: "Vertrag für Zoë.pdf".into(),
                data: data.clone(),
            }],
        })
        .await;

    let trace = traced.trace_with("session_message_unexpected").await;
    assert!(!trace.contains("Kärntner"), "the trace holds the chat text");
    assert!(
        !trace.contains("Vertrag"),
        "the trace holds the attachment name"
    );
    assert!(
        !trace.contains(&format!("{data:?}")),
        "the trace holds the attachment"
    );
    assert!(longest_record(&trace) < LONGEST_RECORD);
    traced.finish().await;
}

/// A room member need not be a saved contact, and it can send messages the room
/// does not expect for as long as it stays.
#[tokio::test(flavor = "multi_thread")]
async fn an_unexpected_message_from_a_room_member_is_traced_without_its_content() {
    let mut traced = TracedClient::connected().await;
    traced
        .client
        .telepathy
        .join_room(vec![traced.id.clone(), traced.peer_id.clone()])
        .await
        .expect("the client joins the room");
    traced.peer.accept_call().await;
    wait_for_room_join_count(&traced.states, &traced.peer_id, 1).await;
    let ringtone = vec![0x5a; 4096];

    traced
        .peer
        .send(ScriptedControl::Hello {
            ringtone: Some(ringtone.clone()),
            sample_rate: DEFAULT_SAMPLE_RATE,
            codec_enabled: true,
            vbr: true,
            residual_bits: 5.0,
            room_hash: None,
            offer_id: 0x6d1f_80b3_27ce_594a,
        })
        .await;

    let trace = traced.trace_with("room_handshake_unexpected_message").await;
    assert!(
        !trace.contains(&format!("{ringtone:?}")),
        "the trace holds the ringtone"
    );
    assert!(longest_record(&trace) < LONGEST_RECORD);
    traced.client.telepathy.end_call().await;
    traced.finish().await;
}
