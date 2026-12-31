use super::{attachments, build_chat_probed_client};
use crate::harness::{EventLog, init_test_tracing, wait_for_connected, wait_for_initial_sessions};
use iroh::SecretKey;
use std::sync::{Arc, Mutex};
use telepathy_core::types::{CodecConfig, Contact};

/// Each side writes more than the other's flow-control window holds, so neither
/// attachment can arrive unless both sides keep reading while they write.
#[tokio::test(flavor = "multi_thread")]
async fn large_attachments_sent_at_the_same_time_both_arrive() {
    init_test_tracing();
    let codec_config = CodecConfig::new(true, true, 5.0);
    let key_a = SecretKey::generate();
    let key_b = SecretKey::generate();
    let contact_a = Contact::new("Rosa Park".to_string(), key_a.public().to_string()).unwrap();
    let contact_b = Contact::new("Marisol Ibáñez".to_string(), key_b.public().to_string()).unwrap();
    let call_states_a = Arc::new(Mutex::new(Vec::new()));
    let call_states_b = Arc::new(Mutex::new(Vec::new()));
    let chat_probe_a = EventLog::default();
    let chat_probe_b = EventLog::default();
    let client_a = build_chat_probed_client(
        key_a,
        vec![contact_b.clone()],
        &codec_config,
        call_states_a.clone(),
        chat_probe_a.clone(),
    )
    .await;
    let client_b = build_chat_probed_client(
        key_b,
        vec![contact_a.clone()],
        &codec_config,
        call_states_b.clone(),
        chat_probe_b.clone(),
    )
    .await;
    client_a.telepathy.start_session(&contact_b).await;
    wait_for_initial_sessions(&client_a, &contact_b, &client_b, &contact_a).await;
    client_a.telepathy.start_call(&contact_b).await.unwrap();
    wait_for_connected(&call_states_a, "crossing attachments client_a").await;
    wait_for_connected(&call_states_b, "crossing attachments client_b").await;

    // Neither the direction nor a lost or repeated part can go unnoticed.
    let content = |seed: u32| -> Vec<u8> {
        (0..6 * 1024 * 1024 / 4)
            .flat_map(|index: u32| {
                index
                    .wrapping_mul(2_654_435_761)
                    .wrapping_add(seed)
                    .to_le_bytes()
            })
            .collect()
    };
    let coast = vec![("coast.raw".to_string(), content(1))];
    let garden = vec![("jardín.raw".to_string(), content(2))];
    let mut to_b = client_a.telepathy.build_chat(
        &contact_b,
        "Photos from the coast".to_string(),
        coast.clone(),
    );
    let mut to_a =
        client_b
            .telepathy
            .build_chat(&contact_a, "Fotos del jardín".to_string(), garden.clone());
    let (sent_by_a, sent_by_b) = tokio::join!(
        client_a.telepathy.send_chat(&mut to_b),
        client_b.telepathy.send_chat(&mut to_a)
    );
    sent_by_a.unwrap();
    sent_by_b.unwrap();
    let (arrived_at_a, arrived_at_b) =
        tokio::join!(chat_probe_a.wait_for_len(1), chat_probe_b.wait_for_len(1));

    assert!(
        arrived_at_a && arrived_at_b,
        "both attachments must arrive: at a {arrived_at_a}, at b {arrived_at_b}"
    );
    // `assert_eq!` would print the megabytes.
    assert!(
        attachments(&chat_probe_b) == [coast],
        "b gets a's file whole"
    );
    assert!(
        attachments(&chat_probe_a) == [garden],
        "a gets b's file whole"
    );
    client_a.telepathy.end_call().await;
    client_a.telepathy.shutdown().await;
    client_b.telepathy.shutdown().await;
}
