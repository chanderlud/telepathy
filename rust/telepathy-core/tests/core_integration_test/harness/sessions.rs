use crate::harness::client::ClientHarness;
use iroh::PublicKey;
use std::time::Duration;
use telepathy_audio::devices::AudioHost;
use telepathy_core::types::Contact;
use tokio::time::interval;
use tracing::info;
use uuid::Uuid;

/// Only for fresh pairs. A reconnect or replacement test cannot use a connection that an
/// earlier session reported.
pub(crate) async fn wait_for_initial_sessions<HA, HB>(
    a: &ClientHarness<HA>,
    a_peer: &Contact,
    b: &ClientHarness<HB>,
    b_peer: &Contact,
) where
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
{
    let peer_on_a = a_peer.get_peer_id();
    let peer_on_b = b_peer.get_peer_id();
    let within = Duration::from_secs(60);
    let (on_a, on_b) = tokio::join!(
        a.session_status_probe
            .wait_for_connected_count(peer_on_a.as_bytes(), 1, within),
        b.session_status_probe
            .wait_for_connected_count(peer_on_b.as_bytes(), 1, within),
    );
    assert!(on_a > 0, "no Connected callback for {peer_on_a}");
    assert!(on_b > 0, "no Connected callback for {peer_on_b}");
}

pub(crate) async fn wait_for_sessions<HA, HB>(
    a: &ClientHarness<HA>,
    a_peer: &Contact,
    b: &ClientHarness<HB>,
    b_peer: &Contact,
) where
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
{
    // The ids must hold for a poll interval, because a collision can still replace the
    // session.
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut prev_a_id = None;
    let mut prev_b_id = None;
    let mut both_present = false;
    loop {
        poll.tick().await;

        let a_id = a
            .telepathy
            .session(&a_peer.get_peer_id())
            .await
            .map(|s| s.id());
        let b_id = b
            .telepathy
            .session(&b_peer.get_peer_id())
            .await
            .map(|s| s.id());

        if !both_present && a_id.is_some() && b_id.is_some() {
            both_present = true;
            prev_a_id = a_id;
            prev_b_id = b_id;
            continue;
        }

        if both_present && a_id == prev_a_id && b_id == prev_b_id {
            info!("both clients have stable session state");
            break;
        }

        if a_id != prev_a_id || b_id != prev_b_id {
            both_present = a_id.is_some() && b_id.is_some();
            prev_a_id = a_id;
            prev_b_id = b_id;
        }

        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for both clients to stabilize sessions; a_id={a_id:?}, b_id={b_id:?}"
        );
    }
}

/// `require_a_id_change` is an earlier session id that client a must have replaced.
pub(crate) async fn wait_for_stable_session_pair<HA, HB>(
    a: &ClientHarness<HA>,
    a_peer: &PublicKey,
    b: &ClientHarness<HB>,
    b_peer: &PublicKey,
    require_a_id_change: Option<Uuid>,
) where
    HA: AudioHost + Send + Sync + Clone + 'static,
    HB: AudioHost + Send + Sync + Clone + 'static,
{
    let mut poll = interval(Duration::from_millis(100));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut prev_a_id: Option<Uuid> = None;
    let mut prev_b_id: Option<Uuid> = None;
    let mut both_present = false;
    loop {
        poll.tick().await;

        let a_id = a.telepathy.session(a_peer).await.map(|s| s.id());
        let b_id = b.telepathy.session(b_peer).await.map(|s| s.id());

        if !both_present && a_id.is_some() && b_id.is_some() {
            both_present = true;
            prev_a_id = a_id;
            prev_b_id = b_id;
            continue;
        }

        if both_present && a_id == prev_a_id && b_id == prev_b_id {
            // The required replacement has not landed yet.
            if require_a_id_change.is_some_and(|required| a_id == Some(required)) {
                prev_a_id = a_id;
                prev_b_id = b_id;
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "timed out waiting for client_a session id to change from {a_id:?}"
                );
                continue;
            }
            info!("both clients have stable post-restart session state");
            return;
        }

        if a_id != prev_a_id || b_id != prev_b_id {
            both_present = a_id.is_some() && b_id.is_some();
            prev_a_id = a_id;
            prev_b_id = b_id;
        }

        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for stable post-restart session pair; a_id={a_id:?}, b_id={b_id:?}"
        );
    }
}
