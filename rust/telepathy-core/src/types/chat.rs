use crate::engine::session::messages::Attachment;
use chrono::{DateTime, Local, SecondsFormat, Utc};
use iroh::PublicKey;
use serde::{Serialize, Serializer};

#[derive(Serialize, Clone, Debug)]
pub struct ChatMessage {
    pub text: String,

    pub(crate) receiver: PublicKey,

    #[serde(rename = "time", serialize_with = "serialize_timestamp_rfc3339_utc")]
    pub(crate) timestamp: DateTime<Local>,

    pub(crate) attachments: Vec<Attachment>,
}

impl ChatMessage {
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn time(&self) -> String {
        self.timestamp.format("%l:%M %p").to_string()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn attachments(&self) -> Vec<(String, Vec<u8>)> {
        self.attachments
            .iter()
            .map(|a| (a.name.clone(), a.data.clone()))
            .collect()
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn clear_attachments(&mut self) {
        for attachment in self.attachments.iter_mut() {
            // Truncating would keep the allocation for as long as the chat is shown.
            attachment.data = Vec::new();
        }
    }
}

/// A file attached to a chat message.
#[derive(Debug, Clone, Serialize)]
pub struct ChatFile {
    pub name: String,
    pub data: Vec<u8>,
}

/// A chat message received from `peer_id`. Plain data: the frontend owns its
/// copy, and the core's is released with the delivery.
#[derive(Debug, Clone)]
pub struct ReceivedChat {
    /// The call the message was sent in, which can be over by now.
    pub call_id: u32,
    pub peer_id: String,
    pub text: String,
    /// The time shown beside the message.
    pub time: String,
    pub attachments: Vec<ChatFile>,
}

fn serialize_timestamp_rfc3339_utc<S>(
    value: &DateTime<Local>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(
        &value
            .with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::Millis, true),
    )
}
