use super::{RoomIdentity, RoomRegistry, live_room};
use crate::engine::Result;
use crate::engine::media::CapturePlan;
use crate::engine::session::messages::RoomMessage;
use iroh::PublicKey;
use std::sync::Arc;
use tokio::select;
use tokio::sync::mpsc::Sender;
use tokio_util::sync::CancellationToken;

impl RoomRegistry {
    pub(super) fn pending_for(
        &self,
        peer: &PublicKey,
    ) -> Result<Option<(RoomIdentity, CancellationToken)>> {
        let pending = self.pending();
        Ok(pending
            .as_ref()
            .filter(|join| self.slot.is_current(join.owner))
            .filter(|join| join.members.contains(peer))
            .and_then(|join| join.admission.as_ref())
            .map(|admission| (admission.identity, admission.completion.clone())))
    }

    pub(super) fn pending_identity(&self, peer: &PublicKey) -> Result<Option<RoomIdentity>> {
        Ok(self.pending_for(peer)?.map(|(identity, _)| identity))
    }

    pub(crate) async fn admits(&self, peer: &PublicKey) -> Result<bool> {
        Ok(self.pending_for(peer)?.is_some() || self.contains(peer).await)
    }

    /// Resolves once neither the live room nor a join still being published has `peer`
    /// as a member.
    pub(crate) async fn no_longer_admits(&self, peer: &PublicKey) {
        loop {
            // Publication takes these locks in the same order, so a join cannot move
            // from pending to live between the two lookups.
            let scope = {
                let active = self.active.read().await;
                let live = live_room(&active)
                    .filter(|room| room.peers.contains(peer))
                    .map(|room| room.cancel.clone());
                match live {
                    Some(ended) => Some(ended),
                    None => self
                        .pending_for(peer)
                        .ok()
                        .flatten()
                        .map(|(_, published_or_revoked)| published_or_revoked),
                }
            };
            match scope {
                Some(changed) => changed.cancelled().await,
                None => return,
            }
        }
    }

    async fn active_capture_plan(
        &self,
        peer: &PublicKey,
        expected: RoomIdentity,
    ) -> Option<Arc<CapturePlan>> {
        self.live(|room| room.serves(peer, expected).then(|| room.capture.clone()))
            .await
    }

    /// The plan the `expected` room captures with. Waits for a join that has not read its
    /// settings yet. Returns `None` when that room is gone or the session stops.
    pub(crate) async fn await_capture_plan(
        &self,
        stop_session: &CancellationToken,
        peer: &PublicKey,
        expected: RoomIdentity,
    ) -> Result<Option<Arc<CapturePlan>>> {
        if let Some(capture) = self.active_capture_plan(peer, expected).await {
            return Ok(Some(capture));
        }
        let announced = self
            .pending()
            .as_ref()
            .filter(|join| join.members.contains(peer))
            .and_then(|join| join.admission.as_ref())
            .filter(|admission| admission.identity == expected)
            .map(|admission| admission.capture.subscribe());
        // The room can publish between the two lookups.
        let Some(mut announced) = announced else {
            return Ok(self.active_capture_plan(peer, expected).await);
        };
        select! {
            biased;
            _ = stop_session.cancelled() => Ok(None),
            // A join that ends without a plan drops the sender.
            capture = announced.wait_for(Option::is_some) => {
                Ok(capture.ok().and_then(|capture| capture.clone()))
            }
        }
    }

    pub(crate) async fn incoming_for(&self, peer: &PublicKey) -> Result<Option<RoomIdentity>> {
        // Publication takes these locks in the same order. No gap between
        // looking up the live generation and checking pending admission.
        let active = self.active.read().await;
        match active.as_ref() {
            Some(_) => Ok(live_room(&active)
                .filter(|room| room.peers.contains(peer))
                .map(|room| room.identity)),
            None => self.pending_identity(peer),
        }
    }

    async fn handshake_for_peer(
        &self,
        peer: &PublicKey,
        expected: RoomIdentity,
    ) -> Option<(Sender<RoomMessage>, CancellationToken)> {
        self.live(|room| {
            room.serves(peer, expected)
                .then(|| (room.sender.clone(), room.cancel.clone()))
        })
        .await
    }

    pub(crate) async fn await_handshake(
        &self,
        stop_session: &CancellationToken,
        peer: &PublicKey,
        expected: RoomIdentity,
    ) -> Result<Option<(Sender<RoomMessage>, CancellationToken)>> {
        loop {
            if let Some(active) = self.handshake_for_peer(peer, expected).await {
                return Ok(Some(active));
            }
            if stop_session.is_cancelled() {
                return Ok(None);
            }

            let Some((identity, completion)) = self.pending_for(peer)? else {
                return Ok(self.handshake_for_peer(peer, expected).await);
            };
            if identity != expected {
                return Ok(None);
            }
            select! {
                biased;
                _ = stop_session.cancelled() => return Ok(None),
                _ = completion.cancelled() => {}
            }
        }
    }
}
