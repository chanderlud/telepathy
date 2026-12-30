use crate::harness::ScriptedControl;
use iroh::PublicKey;
use std::hash::{DefaultHasher, Hash, Hasher};

/// The room hash the app sends for `members` (`room_hash` in
/// `room/registry/mod.rs`).
pub(super) fn room_hash(members: &[PublicKey]) -> u64 {
    members.iter().fold(0, |hash, member| {
        let mut hasher = DefaultHasher::new();
        member.hash(&mut hasher);
        hash ^ hasher.finish()
    })
}

pub(super) fn room_offer(room_hash: u64, offer_id: u64) -> ScriptedControl {
    ScriptedControl::Hello {
        ringtone: None,
        sample_rate: 48_000,
        codec_enabled: true,
        vbr: true,
        residual_bits: 5.0,
        room_hash: Some(room_hash),
        offer_id,
    }
}
