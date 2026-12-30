use crate::harness::{
    DEFAULT_SAMPLE_RATE, ScriptedControl, bind_scripted_peer, build_client, init_test_tracing,
    log_lines_containing, open_scripted_session_with, shared_relay_map,
};
use crate::room::scripted_member::{room_hash, room_offer};
use futures_util::{SinkExt, StreamExt};
use iroh::SecretKey;
use speedy::{Readable, Writable};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use telepathy_audio::devices::{MockAudioHost, MockAudioInput, MockAudioOutput};
use telepathy_core::types::{CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;

/// The unsaved member sorts first, so it dials. Sends what `before` makes of the room
/// hash and then the room offer, and returns the answer to that offer and whether the
/// connection stayed open.
async fn offer_from_an_unsaved_member(
    before: impl FnOnce(u64) -> Vec<ScriptedControl>,
) -> (String, bool) {
    init_test_tracing();
    let (member_key, user_key) = loop {
        let keys = (SecretKey::generate(), SecretKey::generate());
        if keys.0.public() < keys.1.public() {
            break keys;
        }
    };
    let (member, user) = (member_key.public(), user_key.public());
    let client = build_client(
        shared_relay_map(),
        user_key,
        vec![],
        &CodecConfig::new(true, true, 5.0),
        MockAudioHost::new(
            MockAudioInput::default(),
            DEFAULT_SAMPLE_RATE,
            MockAudioOutput,
            DEFAULT_SAMPLE_RATE,
        ),
        Arc::new(Mutex::new(Vec::new())),
    )
    .await;
    client
        .telepathy
        .join_room(vec![member.to_string(), user.to_string()])
        .await
        .unwrap();
    let hash = room_hash(&[member, user]);
    let mut messages = before(hash);
    messages.push(room_offer(hash, 0x0900_0000_0000_0001));
    let mut messages = messages.into_iter();
    let endpoint = bind_scripted_peer(shared_relay_map(), member_key).await;
    let first = messages.next().expect("the offer is always sent");
    let (connection, mut send, mut recv) = open_scripted_session_with(&endpoint, user, first).await;
    for message in messages {
        sleep(Duration::from_millis(50)).await;
        let frame = tokio_util::bytes::Bytes::from(message.write_to_vec().unwrap());
        _ = send.send(frame).await;
    }
    // The app may close the stream instead of answering, so read raw frames.
    let answer = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match recv.next().await {
                Some(Ok(frame)) => {
                    let message = ScriptedControl::read_from_buffer(&frame[..]).unwrap();
                    if message != ScriptedControl::KeepAlive {
                        break format!("{message:?}");
                    }
                }
                Some(Err(error)) => break format!("stream error: {error}"),
                None => break "stream finished".to_string(),
            }
        }
    })
    .await
    .unwrap_or_else(|_| "no answer".to_string());
    let open = connection.close_reason().is_none();
    client.telepathy.shutdown().await;
    endpoint.close().await;
    (answer, open)
}

/// SESS-09: the member's offer comes first and is accepted. The app's own first keepalive
/// tick must not end the session while that offer waits to be read.
#[tokio::test(flavor = "multi_thread")]
async fn sess_09_an_unsaved_members_first_offer_is_accepted() {
    let (answer, _) = offer_from_an_unsaved_member(|_| Vec::new()).await;
    assert!(answer.starts_with("HelloAck"), "{answer}");
}

/// SESS-09: a keepalive ahead of the offer must not end the member's session. A dialer
/// writes one there when its keepalive timer wins over its room reconcile.
#[tokio::test(flavor = "multi_thread")]
async fn sess_09_a_keepalive_before_the_offer_keeps_an_unsaved_members_session() {
    let (answer, open) = offer_from_an_unsaved_member(|_| vec![ScriptedControl::KeepAlive]).await;
    assert!(
        answer.starts_with("HelloAck"),
        "the member's session ended on a keepalive: {answer:?}, connection open {open}"
    );
}

/// SESS-09: an offer the member withdrew before the app read it is discarded, and its next
/// offer on the same connection is accepted.
#[tokio::test(flavor = "multi_thread")]
async fn sess_09_a_withdrawn_offer_keeps_an_unsaved_members_session() {
    const WITHDRAWN: u64 = 0x0900_0000_0000_0002;
    let (answer, open) = offer_from_an_unsaved_member(|hash| {
        vec![
            ScriptedControl::Withdraw {
                offer_id: WITHDRAWN,
            },
            room_offer(hash, WITHDRAWN),
        ]
    })
    .await;
    assert!(
        answer.starts_with("HelloAck"),
        "the member's session ended on a withdrawn offer: {answer:?}, connection open {open}"
    );
}

/// The member's session began while it was no contact. It outlives the room and its end is
/// reported, like that of any other contact.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_saved_during_the_room_keeps_its_session_and_shows_its_end() {
    init_test_tracing();
    let mut keys = [SecretKey::generate(), SecretKey::generate()];
    // The member dials, so that no redial of the user reports a status.
    keys.sort_by_key(SecretKey::public);
    let members = keys.each_ref().map(|key| key.public().to_string());
    let member = Contact::new("Yusuf Demir".to_string(), members[0].clone()).unwrap();
    let me = Contact::new("Ingrid Solberg".to_string(), members[1].clone()).unwrap();
    let mut clients = Vec::new();
    for key in keys {
        let client = build_client(
            shared_relay_map(),
            key,
            vec![],
            &CodecConfig::new(true, true, 5.0),
            MockAudioHost::new(
                MockAudioInput::default(),
                DEFAULT_SAMPLE_RATE,
                MockAudioOutput,
                DEFAULT_SAMPLE_RATE,
            ),
            Arc::new(Mutex::new(Vec::new())),
        )
        .await;
        client.telepathy.join_room(members.to_vec()).await.unwrap();
        clients.push(client);
    }
    let [other, user] = &clients[..] else {
        unreachable!()
    };
    let statuses = &user.session_status_probe;
    let peer = member.get_peer_id();
    let connected = SessionStatus::Connected {
        relayed: false,
        remote_address: String::new(),
    };
    statuses.wait_for(peer.as_bytes(), connected).await;
    let session = user.telepathy.session_id(&peer).await;
    assert!(session.is_some());

    user.telepathy.update_contact(&member);
    other.telepathy.update_contact(&me);
    user.telepathy.end_call().await;
    sleep(Duration::from_secs(1)).await;
    assert_eq!(user.telepathy.session_id(&peer).await, session);
    let ended = log_lines_containing(&["session_room_only_room_ended", &peer.to_string()]);
    assert!(ended.len() <= 1, "the session keeps ending with the room");

    other.telepathy.shutdown().await;
    tokio::time::timeout(
        Duration::from_secs(20),
        statuses.wait_for(peer.as_bytes(), SessionStatus::Inactive),
    )
    .await
    .expect("the contact still shows as connected");
    user.telepathy.shutdown().await;
}
