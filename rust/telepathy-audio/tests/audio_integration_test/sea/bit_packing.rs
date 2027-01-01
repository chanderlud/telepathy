use telepathy_audio::sea::codec::bits::{BitPacker, BitUnpacker};

#[test]
fn bitpacker_bitunpacker_round_trip() {
    for width in 1_u8..=8 {
        let max = (1_u16 << width) - 1;
        let values = [0_u8, (max / 2) as u8, max as u8, 1_u8, (max - 1) as u8];

        let mut packer = BitPacker::default();
        let mut packed = Vec::new();
        for value in values {
            packer.push_into(value as u32, width, &mut packed);
        }
        packer.finish_into(&mut packed);

        let mut unpacker = BitUnpacker::new_const_bits(width);
        unpacker.reset_const(width);
        unpacker.process_bytes(&packed);
        let unpacked = unpacker.finish();

        assert!(unpacked.len() >= values.len());
        assert_eq!(&unpacked[..values.len()], &values);
        assert!(unpacked[values.len()..].iter().all(|&value| value == 0));
    }
}

#[test]
fn bit_packing_round_trip_for_all_widths() {
    for bits in 1u8..=8 {
        let mask = (1u32 << bits) - 1;
        let values: Vec<u8> = (0..257)
            .map(|i| (((i * 37) as u32 + bits as u32) & mask) as u8)
            .collect();

        let mut packer = BitPacker::default();
        let mut encoded = Vec::new();
        for value in &values {
            packer.push_into(*value as u32, bits, &mut encoded);
        }
        packer.finish_into(&mut encoded);

        let split = encoded.len() / 2;
        let mut unpacker = BitUnpacker::new_const_bits(bits);
        unpacker.process_bytes(&encoded[..split]);
        unpacker.process_bytes(&encoded[split..]);

        let decoded = unpacker.finish();

        assert_eq!(
            &decoded[..values.len()],
            values,
            "mismatch for bit width {bits}"
        );
    }
}
