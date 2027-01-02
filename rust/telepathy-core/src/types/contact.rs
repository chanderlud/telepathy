use super::DartError;
use crate::engine::error::ErrorKind;
use iroh::PublicKey;
use std::str::FromStr;
use uuid::Uuid;

/// Contact output gain range in decibels; keep in sync with the contact volume slider.
const MIN_CONTACT_OUTPUT_VOLUME_DB: f32 = -15.0;
const MAX_CONTACT_OUTPUT_VOLUME_DB: f32 = 15.0;

#[derive(Clone, Debug)]
#[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(opaque))]
pub struct Contact {
    pub(crate) id: String,

    pub(crate) nickname: String,

    /// flutter_rust_bridge:ignore
    pub peer_id: PublicKey,

    pub(crate) output_volume: f32,

    /// In rooms, some contacts are dummy representing unknown peers
    pub(crate) is_room_only: bool,
}

impl Contact {
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn new(nickname: String, peer_id: String) -> Result<Contact, DartError> {
        Ok(Self {
            id: Uuid::new_v4().to_string(),
            nickname,
            peer_id: PublicKey::from_str(&peer_id).map_err(|_| ErrorKind::InvalidContactFormat)?,
            output_volume: 0.0,
            is_room_only: false,
        })
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn from_parts(
        id: String,
        nickname: String,
        peer_id: String,
        output_volume: f32,
    ) -> Result<Contact, DartError> {
        Ok(Self {
            id,
            nickname,
            peer_id: PublicKey::from_str(&peer_id).map_err(|_| ErrorKind::InvalidContactFormat)?,
            output_volume: contact_output_volume_from_parts(output_volume),
            is_room_only: false,
        })
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn peer_id(&self) -> String {
        self.peer_id.to_string()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn nickname(&self) -> String {
        self.nickname.clone()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn id(&self) -> String {
        self.id.clone()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn set_nickname(&mut self, nickname: String) {
        self.nickname = nickname;
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn output_volume(&self) -> f32 {
        self.output_volume
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn set_output_volume(&mut self, decibel: f32) {
        self.output_volume = clamp_contact_output_volume(decibel);
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn pub_clone(&self) -> Contact {
        self.clone()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    pub fn get_peer_id(&self) -> PublicKey {
        self.peer_id
    }
}

fn contact_output_volume_in_range(decibel: f32) -> bool {
    decibel.is_finite()
        && (MIN_CONTACT_OUTPUT_VOLUME_DB..=MAX_CONTACT_OUTPUT_VOLUME_DB).contains(&decibel)
}

fn contact_output_volume_from_parts(decibel: f32) -> f32 {
    if contact_output_volume_in_range(decibel) {
        decibel
    } else {
        0.0
    }
}

pub(crate) fn clamp_contact_output_volume(decibel: f32) -> f32 {
    if !decibel.is_finite() {
        0.0
    } else {
        decibel.clamp(MIN_CONTACT_OUTPUT_VOLUME_DB, MAX_CONTACT_OUTPUT_VOLUME_DB)
    }
}
