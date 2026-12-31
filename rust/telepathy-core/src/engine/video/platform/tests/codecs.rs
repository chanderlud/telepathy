use crate::engine::video::VideoCodec;
use crate::engine::video::platform::{Decoder, Device, Encoder, encoder_from_str};

/// The names are those of FFmpeg, and saved settings and the settings page use them.
#[test]
fn encoders_decoders_and_devices_have_their_ffmpeg_names_and_codecs() {
    use VideoCodec::{Av1, H264, Hevc};
    for (name, encoder, codec) in [
        ("libx264", Encoder::Libx264, H264),
        ("h264_nvenc", Encoder::H264Nvenc, H264),
        ("h264_amf", Encoder::H264Amf, H264),
        ("h264_qsv", Encoder::H264Qsv, H264),
        ("h264_vaapi", Encoder::H264Vaapi, H264),
        ("libx265", Encoder::Libx265, Hevc),
        ("hevc_nvenc", Encoder::HevcNvenc, Hevc),
        ("hevc_amf", Encoder::HevcAmf, Hevc),
        ("hevc_qsv", Encoder::HevcQsv, Hevc),
        ("hevc_vaapi", Encoder::HevcVaapi, Hevc),
        ("av1_nvenc", Encoder::Av1Nvenc, Av1),
        ("av1_amf", Encoder::Av1Amf, Av1),
        ("av1_qsv", Encoder::Av1Qsv, Av1),
        ("av1_vaapi", Encoder::Av1Vaapi, Av1),
    ] {
        assert_eq!(encoder_from_str(name), Ok(encoder));
        assert_eq!(encoder.to_string(), name);
        assert_eq!(encoder.codec(), codec);
    }
    for (name, decoder, codec, hardware) in [
        ("h264", Decoder::H264, H264, false),
        ("h264_cuvid", Decoder::H264Cuvid, H264, true),
        ("h264_qsv", Decoder::H264Qsv, H264, true),
        ("hevc", Decoder::Hevc, Hevc, false),
        ("hevc_cuvid", Decoder::HevcCuvid, Hevc, true),
        ("hevc_qsv", Decoder::HevcQsv, Hevc, true),
        ("libdav1d", Decoder::Libdav1d, Av1, false),
        ("av1_cuvid", Decoder::Av1Cuvid, Av1, true),
        ("av1_qsv", Decoder::Av1Qsv, Av1, true),
    ] {
        assert_eq!(name.parse(), Ok(decoder));
        assert_eq!(<&str>::from(decoder), name);
        assert_eq!(decoder.codec(), codec);
        assert_eq!(decoder.is_hardware(), hardware);
    }
    for (name, device) in [
        ("DirectShow", Device::DirectShow),
        ("GDI Grab", Device::GdiGrab),
        ("Desktop Duplication", Device::DesktopDuplication),
        ("X11 Grab", Device::X11Grab),
    ] {
        assert_eq!(name.parse(), Ok(device.clone()));
        assert_eq!(device.to_string(), name);
    }
    let camera = Device::AVFoundation(vec!["Capture screen 0".into()]);
    assert_eq!(camera.to_string(), r#"AVFoundation: ["Capture screen 0"]"#);
    assert_eq!("libx266".parse::<Encoder>(), Err(()));
    assert_eq!("vp9".parse::<Decoder>(), Err(()));
    assert_eq!("gdigrab".parse::<Device>(), Err(()));
}
