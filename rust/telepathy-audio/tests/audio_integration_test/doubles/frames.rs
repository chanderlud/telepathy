use bytes::Bytes;
use telepathy_audio::FRAME_SIZE;

pub fn patterned_samples(total_samples: usize) -> Vec<f32> {
    (0..total_samples)
        .map(|idx| {
            let value = ((idx as i32 * 173) % 32_000) - 16_000;
            value as f32 / i16::MAX as f32
        })
        .collect()
}

pub fn raw_frame_from_i16(samples: &[i16]) -> Bytes {
    let mut frame = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        frame.extend_from_slice(&sample.to_ne_bytes());
    }
    Bytes::from(frame)
}

pub fn raw_frame_with_start(start: i16) -> Bytes {
    let samples: Vec<i16> = (0..FRAME_SIZE).map(|idx| start + idx as i16).collect();
    raw_frame_from_i16(&samples)
}

pub fn bytes_to_i16_samples(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|chunk| i16::from_ne_bytes([chunk[0], chunk[1]]))
        .collect()
}
