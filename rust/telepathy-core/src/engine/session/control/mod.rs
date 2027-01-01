mod reader;
mod writer;

pub(crate) use reader::ControlReader;
pub(crate) use writer::ControlWriter;

use crate::engine::session::messages::ProtocolMessage;
use crate::engine::{Result, SESSION_MAX_FRAME_LENGTH, error::ErrorKind};
use futures_util::StreamExt;
use iroh::endpoint::RecvStream;
use speedy::Readable;
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};

/// The framing of both directions of the control stream.
pub(crate) fn control_codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .max_frame_length(SESSION_MAX_FRAME_LENGTH)
        .length_field_type::<u64>()
        .new_codec()
}

pub(crate) async fn read_message(
    transport: &mut FramedRead<RecvStream, LengthDelimitedCodec>,
) -> Result<ProtocolMessage> {
    if let Some(Ok(buffer)) = transport.next().await {
        let message = ProtocolMessage::read_from_buffer(&buffer[..])?;
        Ok(message)
    } else {
        Err(ErrorKind::TransportRecv.into())
    }
}

#[cfg(test)]
mod tests;
