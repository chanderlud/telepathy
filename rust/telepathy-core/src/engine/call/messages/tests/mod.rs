mod byte_samples;
mod payloads;
mod reasons;

use super::{Attachment, AudioHeader};

fn fixed_audio_header() -> AudioHeader {
    AudioHeader {
        sample_rate: 48_000,
        codec_enabled: true,
        vbr: false,
        residual_bits: 5.0,
    }
}

fn fixed_attachment() -> Attachment {
    Attachment {
        name: "π".into(),
        data: vec![0x00, 0xff],
    }
}
