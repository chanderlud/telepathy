use bytes::BytesMut;
#[cfg(not(target_family = "wasm"))]
use criterion::{Criterion, criterion_group, criterion_main};
use nnnoiseless::FRAME_SIZE;
use std::hint::black_box;
use telepathy_audio::sea::{
    codec::{
        bits::{BitPacker, BitUnpacker},
        file::SeaFileHeader,
    },
    decoder::SeaDecoder,
    encoder::{EncoderSettings, SeaEncoder},
};
#[cfg(target_family = "wasm")]
use wasm_bindgen_test::{Criterion, wasm_bindgen_bench};

const SAMPLE_RATE: u32 = 48_000;

fn sine_frame(freq_hz: f32) -> [i16; FRAME_SIZE] {
    let mut frame = [0_i16; FRAME_SIZE];
    for (i, sample) in frame.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE as f32;
        *sample = ((2.0 * std::f32::consts::PI * freq_hz * t).sin() * 16_000.0) as i16;
    }
    frame
}

fn header_from_encoder(
    channels: u8,
    frames_per_chunk: u16,
    sample_rate: u32,
    chunk_size: u16,
) -> SeaFileHeader {
    SeaFileHeader {
        version: 1,
        channels,
        chunk_size,
        frames_per_chunk,
        sample_rate,
    }
}

#[cfg_attr(target_family = "wasm", wasm_bindgen_bench)]
pub fn bench_cbr_encode(c: &mut Criterion) {
    let cbr_frame = sine_frame(440.0);
    c.bench_function("bench_cbr_encode", |b| {
        let settings = EncoderSettings::default();
        let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings).unwrap();
        let mut buffer = BytesMut::with_capacity(4096);
        encoder
            .encode_frame(cbr_frame, &mut buffer)
            .expect("cbr warm-up encode should succeed");
        // Keep buffer at steady-state length so benchmark focuses on codec cost.
        buffer.resize(encoder.chunk_size() as usize, 0);
        b.iter(|| {
            encoder
                .encode_frame(black_box(cbr_frame), black_box(&mut buffer))
                .unwrap();
            black_box(&buffer);
        });
    });
}

#[cfg_attr(target_family = "wasm", wasm_bindgen_bench)]
pub fn bench_vbr_encode(c: &mut Criterion) {
    let vbr_frame = sine_frame(660.0);
    c.bench_function("bench_vbr_encode", |b| {
        let settings = EncoderSettings {
            vbr: true,
            ..EncoderSettings::default()
        };
        let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings).unwrap();
        let mut buffer = BytesMut::with_capacity(4096);
        encoder
            .encode_frame(vbr_frame, &mut buffer)
            .expect("vbr warm-up encode should succeed");
        // Keep buffer at steady-state length so benchmark focuses on codec cost.
        buffer.resize(encoder.chunk_size() as usize, 0);
        b.iter(|| {
            encoder
                .encode_frame(black_box(vbr_frame), black_box(&mut buffer))
                .unwrap();
            black_box(&buffer);
        });
    });
}

#[cfg_attr(target_family = "wasm", wasm_bindgen_bench)]
pub fn bench_cbr_decode(c: &mut Criterion) {
    let cbr_frame = sine_frame(440.0);
    c.bench_function("bench_cbr_decode", |b| {
        let settings = EncoderSettings::default();
        let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings.clone()).unwrap();
        let mut encoded = BytesMut::new();
        encoder.encode_frame(cbr_frame, &mut encoded).unwrap();
        let header = header_from_encoder(
            1,
            settings.frames_per_chunk,
            SAMPLE_RATE,
            encoder.chunk_size(),
        );
        let mut decoder = SeaDecoder::new(header).unwrap();
        let mut output = [0_i16; FRAME_SIZE];

        b.iter(|| {
            decoder
                .decode_frame(black_box(encoded.as_ref()), black_box(&mut output))
                .unwrap();
            black_box(&output);
        });
    });
}

#[cfg_attr(target_family = "wasm", wasm_bindgen_bench)]
pub fn bench_vbr_decode(c: &mut Criterion) {
    let vbr_frame = sine_frame(660.0);
    c.bench_function("bench_vbr_decode", |b| {
        let settings = EncoderSettings {
            vbr: true,
            ..EncoderSettings::default()
        };
        let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings.clone()).unwrap();
        let mut encoded = BytesMut::new();
        encoder.encode_frame(vbr_frame, &mut encoded).unwrap();
        let header = header_from_encoder(
            1,
            settings.frames_per_chunk,
            SAMPLE_RATE,
            encoder.chunk_size(),
        );
        let mut decoder = SeaDecoder::new(header).unwrap();
        let mut output = [0_i16; FRAME_SIZE];

        b.iter(|| {
            decoder
                .decode_frame(black_box(encoded.as_ref()), black_box(&mut output))
                .unwrap();
            black_box(&output);
        });
    });
}

#[cfg_attr(target_family = "wasm", wasm_bindgen_bench)]
pub fn bench_cbr_encode_decode_roundtrip(c: &mut Criterion) {
    let cbr_frame = sine_frame(440.0);
    c.bench_function("bench_cbr_encode_decode_roundtrip", |b| {
        let settings = EncoderSettings::default();
        let mut encoder = SeaEncoder::new(1, SAMPLE_RATE, settings.clone()).unwrap();
        let mut encoded = BytesMut::new();
        encoder.encode_frame(cbr_frame, &mut encoded).unwrap();

        let header = header_from_encoder(
            1,
            settings.frames_per_chunk,
            SAMPLE_RATE,
            encoder.chunk_size(),
        );
        let mut decoder = SeaDecoder::new(header).unwrap();
        let mut output = [0_i16; FRAME_SIZE];

        b.iter(|| {
            encoder
                .encode_frame(black_box(cbr_frame), black_box(&mut encoded))
                .unwrap();
            decoder
                .decode_frame(black_box(encoded.as_ref()), black_box(&mut output))
                .unwrap();
            black_box(&output);
        });
    });
}

#[cfg_attr(target_family = "wasm", wasm_bindgen_bench)]
pub fn bench_bitpacker_roundtrip(c: &mut Criterion) {
    c.bench_function("bench_bitpacker_roundtrip", |b| {
        let residuals: Vec<u8> = (0..FRAME_SIZE).map(|i| (i % 8) as u8).collect();
        let mut packer = BitPacker::default();
        let mut unpacker = BitUnpacker::new_const_bits(3);
        let mut packed = Vec::new();

        b.iter(|| {
            packer.reset_writer();
            packed.clear();
            for value in residuals.iter() {
                packer.push_into(*value as u32, 3, &mut packed);
            }
            packer.finish_into(&mut packed);

            unpacker.reset_const(3);
            unpacker.process_bytes(&packed);
            let unpacked = unpacker.finish();

            black_box(unpacked);
        });
    });
}

#[cfg(not(target_family = "wasm"))]
criterion_group!(
    benches,
    bench_cbr_encode,
    bench_vbr_encode,
    bench_cbr_decode,
    bench_vbr_decode,
    bench_cbr_encode_decode_roundtrip,
    bench_bitpacker_roundtrip
);

#[cfg(not(target_family = "wasm"))]
criterion_main!(benches);

#[cfg(target_family = "wasm")]
fn main() {}
