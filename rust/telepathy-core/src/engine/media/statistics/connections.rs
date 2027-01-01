//! What a call measures of its connections.

use crate::types::MemberStatistics;
use iroh::PublicKey;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};

/// The latest measurements of one connection. Its monitor writes them, and the calls on
/// the connection read them.
#[derive(Clone, Debug, Default)]
pub(crate) struct ConnectionStatistics {
    latest: Arc<StdMutex<ConnectionSample>>,
}

impl ConnectionStatistics {
    pub(crate) fn record_traffic(&self, uploaded: usize, downloaded: usize) {
        let mut latest = self.lock();
        latest.uploaded = uploaded;
        latest.downloaded = downloaded;
    }

    pub(crate) fn record_latency(&self, milliseconds: usize) {
        self.lock().latency = Some(milliseconds);
    }

    pub(super) fn sample(&self) -> ConnectionSample {
        *self.lock()
    }

    fn lock(&self) -> MutexGuard<'_, ConnectionSample> {
        self.latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ConnectionSample {
    /// In milliseconds, or `None` until it was measured. A local network can have 0.
    pub(super) latency: Option<usize>,
    /// Bytes since the connection opened, which can be long before the call.
    pub(super) uploaded: usize,
    pub(super) downloaded: usize,
}

/// The connections of a room's members, and the traffic of everyone who was in it.
#[derive(Clone, Default)]
pub(crate) struct RoomStatistics {
    members: Arc<StdMutex<BTreeMap<PublicKey, Member>>>,
}

impl RoomStatistics {
    /// Counts `connection` towards the room until the returned leg is dropped. It takes
    /// the place of an earlier leg of the same member.
    pub(crate) fn admit(
        &self,
        peer: PublicKey,
        leg: u64,
        connection: ConnectionStatistics,
    ) -> MemberLeg {
        let mut members = self.lock();
        let member = members.entry(peer).or_default();
        member.end_leg();
        member.leg = Some(Leg {
            number: leg,
            at_join: connection.sample(),
            connection,
        });
        MemberLeg {
            room: self.clone(),
            peer,
            number: leg,
        }
    }

    pub(super) fn sample(&self) -> CallSample {
        let mut sample = CallSample::default();
        for (peer, member) in self.lock().iter() {
            let (uploaded, downloaded) = member.traffic();
            sample.uploaded += uploaded;
            sample.downloaded += downloaded;
            let Some(leg) = &member.leg else {
                continue;
            };
            let latency = leg.connection.sample().latency;
            sample.latency = sample.latency.max(latency.unwrap_or_default());
            sample.members.push(MemberStatistics {
                peer_id: peer.to_string(),
                latency,
                upload_bandwidth: uploaded,
                download_bandwidth: downloaded,
            });
        }
        sample
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<PublicKey, Member>> {
        self.members
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// What a call reports of its connections.
#[derive(Default)]
pub(super) struct CallSample {
    pub(super) latency: usize,
    pub(super) uploaded: usize,
    pub(super) downloaded: usize,
    pub(super) members: Vec<MemberStatistics>,
}

#[derive(Default)]
struct Member {
    leg: Option<Leg>,
    /// The traffic of the member's earlier legs.
    uploaded: usize,
    downloaded: usize,
}

impl Member {
    fn traffic(&self) -> (usize, usize) {
        let (uploaded, downloaded) = self.leg.as_ref().map(Leg::traffic).unwrap_or_default();
        (self.uploaded + uploaded, self.downloaded + downloaded)
    }

    fn end_leg(&mut self) {
        (self.uploaded, self.downloaded) = self.traffic();
        self.leg = None;
    }
}

struct Leg {
    number: u64,
    connection: ConnectionStatistics,
    at_join: ConnectionSample,
}

impl Leg {
    fn traffic(&self) -> (usize, usize) {
        let now = self.connection.sample();
        (
            now.uploaded.saturating_sub(self.at_join.uploaded),
            now.downloaded.saturating_sub(self.at_join.downloaded),
        )
    }
}

/// Keeps a member's connection in the statistics of its room.
pub(crate) struct MemberLeg {
    room: RoomStatistics,
    peer: PublicKey,
    number: u64,
}

impl Drop for MemberLeg {
    fn drop(&mut self) {
        let mut members = self.room.lock();
        let Some(member) = members.get_mut(&self.peer) else {
            return;
        };
        // A leg that was replaced ends after the next one was admitted.
        if member
            .leg
            .as_ref()
            .is_some_and(|leg| leg.number == self.number)
        {
            member.end_leg();
        }
    }
}
