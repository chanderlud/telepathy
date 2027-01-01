use super::{RINGTONE, mock_host, scripted_callee};
use crate::harness::{
    ScriptedControl, ScriptedRecv, bind_scripted_peer_with_alpn, build_client, init_test_tracing,
    read_scripted_control, shared_address_lookup, shared_relay_map, wait_for_slot_idle,
};
use iroh::{EndpointAddr, SecretKey};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use telepathy_core::types::{CodecConfig, Contact, SessionStatus};
use tokio::time::sleep;

/// The protocol before tagged audio frames and live codec settings.
const SESSION_3_ALPN: &[u8] = b"telepathy/session/3";

/// Both directions run at once so that their handshake timeouts overlap. The old peer's
/// count of incoming connections only shows that the dial reached it, because every
/// retransmission after a refusal counts as another one.
#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_session_3_peer_is_refused_in_both_directions() {
    init_test_tracing();
    let relay_map = shared_relay_map();
    let old_key = SecretKey::generate();
    let old_id = old_key.public();
    let old = bind_scripted_peer_with_alpn(relay_map, old_key, SESSION_3_ALPN).await;
    old.online().await;
    shared_address_lookup().add_endpoint_info(old.addr());
    let old_contact = Contact::new("Þórunn on an old build".into(), old_id.to_string()).unwrap();

    let incoming = Arc::new(AtomicUsize::new(0));
    let completed = Arc::new(AtomicUsize::new(0));
    let acceptor = {
        let old = old.clone();
        let incoming = Arc::clone(&incoming);
        let completed = Arc::clone(&completed);
        tokio::spawn(async move {
            while let Some(connection) = old.accept().await {
                incoming.fetch_add(1, Ordering::SeqCst);
                let completed = Arc::clone(&completed);
                tokio::spawn(async move {
                    if connection.await.is_ok() {
                        completed.fetch_add(1, Ordering::SeqCst);
                    }
                });
            }
        })
    };

    let identity = SecretKey::generate();
    let new_id = identity.public();
    let client = build_client(
        relay_map,
        identity,
        vec![old_contact.clone()],
        &CodecConfig::new(true, true, 5.0),
        mock_host(),
        Default::default(),
    )
    .await;

    // The old peer dials the new one, through the relay both share.
    let old_dial = {
        let old = old.clone();
        let relay = old.addr().relay_urls().next().unwrap().clone();
        tokio::spawn(async move {
            let connecting = old
                .connect_with_opts(
                    EndpointAddr::new(new_id).with_relay_url(relay),
                    SESSION_3_ALPN,
                    Default::default(),
                )
                .await
                .map_err(|error| error.to_string())?;
            connecting.await.map_err(|error| error.to_string())
        })
    };

    client
        .telepathy
        .try_start_session(&old_contact)
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(45),
        client
            .session_status_probe
            .wait_for(old_id.as_bytes(), SessionStatus::Inactive),
    )
    .await
    .expect("the new peer must report the old peer as unreachable");
    let peer = old_id.to_string();
    let dials_at_inactive = client
        .session_status_probe
        .connecting_count(old_id.as_bytes());
    let connects_at_inactive =
        crate::harness::log_lines_containing(&["connect_failed", &peer]).len() + 1;
    let old_dial = tokio::time::timeout(Duration::from_secs(45), old_dial)
        .await
        .expect("the old peer's dial must settle")
        .expect("the old peer's dial task");
    sleep(Duration::from_secs(3)).await;
    let dials_later = client
        .session_status_probe
        .connecting_count(old_id.as_bytes());
    let abandoned = crate::harness::log_lines_containing(&["connect_abandoned", &peer]).len();
    let reached_old_peer = incoming.load(Ordering::SeqCst);
    let session = client.telepathy.session_id(&old_id).await;
    let call = client.telepathy.start_call(&old_contact).await;

    tokio::time::timeout(Duration::from_secs(10), client.telepathy.shutdown())
        .await
        .expect("the new peer shuts down cleanly");
    old.close().await;
    acceptor.abort();

    assert!(
        old_dial.is_err(),
        "a session/3 dial must not connect to a session/4 peer"
    );
    assert_eq!(
        completed.load(Ordering::SeqCst),
        0,
        "a session/4 dial must not complete a session/3 handshake"
    );
    assert!(
        reached_old_peer > 0,
        "the new peer's dial must reach the old peer"
    );
    assert_eq!(dials_at_inactive, 1, "the new peer dials the old peer once");
    assert!(
        (1..=5).contains(&connects_at_inactive),
        "the new peer's dial must make a bounded number of connect attempts, made \
         {connects_at_inactive}"
    );
    assert_eq!(
        (dials_later, abandoned),
        (dials_at_inactive, 1),
        "the new peer must not keep re-dialing an unreachable old peer"
    );
    assert_eq!(session, None, "no session is admitted for the old peer");
    assert_eq!(
        call.expect_err("no call can start without a session")
            .to_string(),
        "No session found for contact"
    );
}

/// Reads control messages until the next `Hello` and returns its ringtone.
async fn next_ringtone(recv: &mut ScriptedRecv) -> Option<Vec<u8>> {
    loop {
        match read_scripted_control(recv).await {
            ScriptedControl::Hello { ringtone, .. } => return ringtone,
            _ => continue,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn offer_protocol_never_carries_a_ringtone_that_is_not_sea() {
    init_test_tracing();
    let mut fixture = scripted_callee("Zoë Castellanos", "Ngozi Adébáyọ̀").await;
    let caller = &fixture.caller.telepathy;
    caller
        .set_custom_ringtone(Some(RINGTONE.to_vec()))
        .expect("a SEA file is accepted");

    let mut too_large = RINGTONE.to_vec();
    too_large.resize(4 * 1024 * 1024 + 1, 0);
    let refused = [
        ("no bytes", Vec::new()),
        ("a text file", b"Einkaufsliste: Brot, K\xc3\xa4se".to_vec()),
        ("a WAV header", b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0".to_vec()),
        ("a SEA header cut short", RINGTONE[..13].to_vec()),
        ("a SEA header without a sound", RINGTONE[..14].to_vec()),
        (
            "a SEA file cut short",
            RINGTONE[..RINGTONE.len() - 7].to_vec(),
        ),
        (
            "a SEA file with a damaged chunk",
            [&RINGTONE[..14], &[0; 4096]].concat(),
        ),
        ("a SEA file over 4 MiB", too_large),
    ];
    let accepted: Vec<&str> = refused
        .into_iter()
        .filter(|(_, bytes)| caller.set_custom_ringtone(Some(bytes.clone())).is_ok())
        .map(|(name, _)| name)
        .collect();

    caller
        .start_call(&fixture.callee)
        .await
        .expect("the caller places an offer");
    let sent = next_ringtone(&mut fixture.recv).await;
    caller.end_call().await;
    wait_for_slot_idle(&fixture.caller, &fixture.callee.get_peer_id().to_string()).await;

    caller
        .set_custom_ringtone(None)
        .expect("a ringtone can be removed");
    caller
        .start_call(&fixture.callee)
        .await
        .expect("the caller places another offer");
    let sent_after_removal = next_ringtone(&mut fixture.recv).await;
    caller.end_call().await;
    caller.shutdown().await;
    fixture.endpoint.close().await;

    assert!(accepted.is_empty(), "the setter accepted {accepted:?}");
    assert!(
        sent.as_deref() == Some(RINGTONE),
        "the offer must carry the last accepted ringtone"
    );
    assert_eq!(sent_after_removal, None);
}
