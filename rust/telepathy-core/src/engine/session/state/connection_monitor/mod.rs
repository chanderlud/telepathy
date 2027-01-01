use super::SessionState;
use super::peer_silence::{Challenge, PeerSilence};
use crate::engine::directory::{DirectoryHandle, Replacement};
use crate::engine::frontend_events::FrontendEvents;
use crate::engine::runtime::mark_relayed;
use crate::types::SessionStatus;
use iroh::endpoint::{Connection, Path, VarInt};
use iroh::{PublicKey, TransportAddr};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use tokio::select;
#[cfg(not(target_family = "wasm"))]
use tokio::time::interval;
use tracing::{debug, info, warn};
#[cfg(target_family = "wasm")]
use wasmtimer::tokio::interval;

impl SessionState {
    /// The connection `newer` of the peer waits behind this session. The session gives way
    /// to it if its own connection turns out to be dead, see [`PeerSilence`].
    pub(crate) fn challenge_for_newer_connection(&self, newer: &Connection) {
        *self
            .newer_connection
            .lock()
            .expect("newer connection lock poisoned") = Some(newer.weak_handle());
        self.newer_connection_arrived.notify_one();
    }

    /// The datagrams received on the connection that waits behind this session, while
    /// something still holds that connection.
    fn newer_connection_received(&self) -> Option<u64> {
        let newer = self
            .newer_connection
            .lock()
            .expect("newer connection lock poisoned")
            .as_ref()?
            .upgrade()?;
        Some(newer.stats().udp_rx.datagrams)
    }

    /// Samples the connection every second, and tells the frontend where it runs when
    /// that changed or the frontend has not heard it. Closes a connection that stays
    /// silent while the peer is heard on a newer one that waits.
    pub(crate) async fn connection_monitor(
        &self,
        connection: &Connection,
        directory: &DirectoryHandle,
        events: &FrontendEvents,
        peer: PublicKey,
    ) {
        let mut interval = interval(Duration::from_secs(1));
        interval.tick().await;
        // The path this monitor last asked the directory to report. The directory refuses
        // while the session is not the peer's current one, and marks it unreported when
        // it becomes current again.
        let mut offered: Option<PrimaryPath> = None;
        let mut silence = PeerSilence::new(connection.stats().udp_rx.datagrams);

        loop {
            select! {
                _ = self.stop_session.cancelled() => break,
                _ = self.newer_connection_arrived.notified() => {
                    if let Some(newer_received) = self.newer_connection_received() {
                        silence.challenge(connection.stats().udp_rx.datagrams, newer_received);
                    }
                }
                _ = interval.tick() => {
                    if connection.close_reason().is_some() {
                        break;
                    }

                    let stats = connection.stats();
                    self.upload_bandwidth.store(stats.udp_tx.bytes as usize, Relaxed);
                    self.download_bandwidth.store(stats.udp_rx.bytes as usize, Relaxed);

                    match silence.observe(stats.udp_rx.datagrams, self.newer_connection_received()) {
                        Some(Challenge::Answered) => {
                            info!(event = "session_heard_beside_newer_connection", peer.id = %peer, session.id = %self.id);
                        }
                        // The session ends as on a connection that timed out, which this
                        // one would have done later.
                        Some(Challenge::Unanswered)
                            if matches!(
                                directory.replacement_for(peer, self.id, false).await,
                                Some(Replacement::Candidate)
                            ) =>
                        {
                            warn!(event = "session_silent_beside_newer_connection", peer.id = %peer, session.id = %self.id);
                            connection.close(VarInt::from_u32(0), b"silent beside a newer connection");
                            break;
                        }
                        _ => {}
                    }

                    match self.sample_primary_path(connection) {
                        Some(path) if self.status_unreported() || offered.as_ref() != Some(&path) => {
                            directory
                                .report_connected(peer, self.id, path.status(), events.clone())
                                .await;
                            offered = Some(path);
                        }
                        Some(_) => {}
                        None => info!(event = "no_primary_connection", peer.id = %peer),
                    }
                }
            }
        }
    }

    /// Records the latency of the connection's primary path and returns what the
    /// frontend shows of it. The path with the most traffic counts as primary.
    fn sample_primary_path(&self, connection: &Connection) -> Option<PrimaryPath> {
        let paths = connection.paths();
        let mut max_data = u64::MIN;
        let mut primary_connection: Option<Path> = None;

        for path in paths.iter() {
            let stats = path.stats();
            // `Path`'s Debug output includes the whole QUIC connection state, so log
            // scalar fields only.
            debug!(
                event = "connection_path",
                path.id = ?path.id(),
                path.remote = ?path.remote_addr(),
                path.selected = path.is_selected(),
                path.rtt_ms = path.rtt().as_millis() as u64,
            );

            let bandwidth = stats.udp_rx.bytes + stats.udp_tx.bytes;
            if path.is_relay() {
                mark_relayed(connection, path.id());
            }
            if bandwidth > max_data {
                max_data = bandwidth;
                primary_connection = Some(path);
            }
        }

        let primary_connection = primary_connection?;
        self.latency
            .store(primary_connection.rtt().as_millis() as usize, Relaxed);
        Some(PrimaryPath {
            relayed: primary_connection.is_relay(),
            remote_address: match primary_connection.remote_addr() {
                TransportAddr::Ip(socket) => socket.ip().to_string(),
                TransportAddr::Relay(relay_url) => relay_identifier(relay_url),
                TransportAddr::Custom(_) => "custom".to_string(),
                _ => "unknown".to_string(),
            },
        })
    }
}

/// What the frontend shows of a session's connection.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PrimaryPath {
    relayed: bool,
    remote_address: String,
}

impl PrimaryPath {
    fn status(&self) -> SessionStatus {
        SessionStatus::Connected {
            relayed: self.relayed,
            remote_address: self.remote_address.clone(),
        }
    }
}

fn relay_identifier(relay_url: &iroh::RelayUrl) -> String {
    let port = relay_url.port().map(|port| format!(":{port}"));

    match relay_url.host() {
        Some(url::Host::Domain(domain)) => {
            let mut labels = domain.trim_end_matches('.').split('.');
            let first = labels.next().unwrap_or("unknown");
            let identifier = if first.eq_ignore_ascii_case("relay") {
                labels
                    .next()
                    .map(|second| format!("{first}.{second}"))
                    .unwrap_or_else(|| first.to_string())
            } else {
                first.to_string()
            };
            format!("{identifier}{}", port.as_deref().unwrap_or_default())
        }
        Some(url::Host::Ipv4(address)) => {
            format!("{address}{}", port.as_deref().unwrap_or_default())
        }
        Some(url::Host::Ipv6(address)) => match port {
            Some(port) => format!("[{address}]{port}"),
            None => address.to_string(),
        },
        None => "unknown".to_string(),
    }
}

#[cfg(test)]
mod tests;
