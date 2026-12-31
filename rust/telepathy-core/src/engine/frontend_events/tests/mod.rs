mod chat;
mod forwarders;
mod heard;
mod prompts;
mod rooms;
mod sleeping_frontend;
mod statuses;

pub(crate) use heard::Heard;

use crate::types::IncomingCall;
use iroh::PublicKey;

fn prompt(call: u32, peer: PublicKey) -> IncomingCall {
    IncomingCall {
        prompt_id: call,
        peer_id: peer.to_string(),
        ringtone: None,
    }
}
