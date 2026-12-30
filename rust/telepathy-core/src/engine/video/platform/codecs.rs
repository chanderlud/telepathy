//! The encoders and decoders of FFmpeg that the app uses.

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use super::selected;
use crate::engine::video::VideoCodec;
use speedy::{Readable, Writable};
use std::fmt::Display;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Readable, Writable)]
pub(crate) enum Encoder {
    Libx264,
    H264Nvenc,
    H264Amf,
    H264Qsv,
    H264Vaapi,
    Libx265,
    HevcNvenc,
    HevcAmf,
    HevcQsv,
    HevcVaapi,
    Av1Nvenc,
    Av1Amf,
    Av1Qsv,
    Av1Vaapi,
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
impl Encoder {
    pub(super) const fn codec(self) -> VideoCodec {
        match self {
            Self::Libx264 | Self::H264Nvenc | Self::H264Amf | Self::H264Qsv | Self::H264Vaapi => {
                VideoCodec::H264
            }
            Self::Libx265 | Self::HevcNvenc | Self::HevcAmf | Self::HevcQsv | Self::HevcVaapi => {
                VideoCodec::Hevc
            }
            Self::Av1Nvenc | Self::Av1Amf | Self::Av1Qsv | Self::Av1Vaapi => VideoCodec::Av1,
        }
    }
}

impl From<Encoder> for &'static str {
    fn from(encoder: Encoder) -> Self {
        match encoder {
            Encoder::Libx264 => "libx264",
            Encoder::H264Nvenc => "h264_nvenc",
            Encoder::H264Amf => "h264_amf",
            Encoder::H264Qsv => "h264_qsv",
            Encoder::H264Vaapi => "h264_vaapi",
            Encoder::Libx265 => "libx265",
            Encoder::HevcNvenc => "hevc_nvenc",
            Encoder::HevcAmf => "hevc_amf",
            Encoder::HevcQsv => "hevc_qsv",
            Encoder::HevcVaapi => "hevc_vaapi",
            Encoder::Av1Nvenc => "av1_nvenc",
            Encoder::Av1Amf => "av1_amf",
            Encoder::Av1Qsv => "av1_qsv",
            Encoder::Av1Vaapi => "av1_vaapi",
        }
    }
}

impl Display for Encoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str((*self).into())
    }
}

impl FromStr for Encoder {
    type Err = ();

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "libx264" => Ok(Self::Libx264),
            "h264_nvenc" => Ok(Self::H264Nvenc),
            "h264_amf" => Ok(Self::H264Amf),
            "h264_qsv" => Ok(Self::H264Qsv),
            "h264_vaapi" => Ok(Self::H264Vaapi),
            "libx265" => Ok(Self::Libx265),
            "hevc_nvenc" => Ok(Self::HevcNvenc),
            "hevc_amf" => Ok(Self::HevcAmf),
            "hevc_qsv" => Ok(Self::HevcQsv),
            "hevc_vaapi" => Ok(Self::HevcVaapi),
            "av1_nvenc" => Ok(Self::Av1Nvenc),
            "av1_amf" => Ok(Self::Av1Amf),
            "av1_qsv" => Ok(Self::Av1Qsv),
            "av1_vaapi" => Ok(Self::Av1Vaapi),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decoder {
    H264,
    H264Cuvid,
    H264Qsv,
    Hevc,
    HevcCuvid,
    HevcQsv,
    Libdav1d,
    Av1Cuvid,
    Av1Qsv,
}

impl Decoder {
    pub(crate) const fn codec(self) -> VideoCodec {
        match self {
            Self::H264 | Self::H264Cuvid | Self::H264Qsv => VideoCodec::H264,
            Self::Hevc | Self::HevcCuvid | Self::HevcQsv => VideoCodec::Hevc,
            Self::Libdav1d | Self::Av1Cuvid | Self::Av1Qsv => VideoCodec::Av1,
        }
    }

    /// Hardware decoders are listed whenever FFmpeg was built with them, so they must be
    /// proven on this machine before use.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(crate) const fn is_hardware(self) -> bool {
        !matches!(self, Self::H264 | Self::Hevc | Self::Libdav1d)
    }

    /// Lower ranks are preferred: NVIDIA, then Intel Quick Sync, then software.
    pub(super) const fn preference(self) -> u8 {
        match self {
            Self::H264Cuvid | Self::HevcCuvid | Self::Av1Cuvid => 0,
            Self::H264Qsv | Self::HevcQsv | Self::Av1Qsv => 1,
            Self::H264 | Self::Hevc | Self::Libdav1d => 2,
        }
    }
}

impl From<Decoder> for &'static str {
    fn from(decoder: Decoder) -> Self {
        match decoder {
            Decoder::H264 => "h264",
            Decoder::H264Cuvid => "h264_cuvid",
            Decoder::H264Qsv => "h264_qsv",
            Decoder::Hevc => "hevc",
            Decoder::HevcCuvid => "hevc_cuvid",
            Decoder::HevcQsv => "hevc_qsv",
            Decoder::Libdav1d => "libdav1d",
            Decoder::Av1Cuvid => "av1_cuvid",
            Decoder::Av1Qsv => "av1_qsv",
        }
    }
}

impl FromStr for Decoder {
    type Err = ();

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "h264" => Ok(Self::H264),
            "h264_cuvid" => Ok(Self::H264Cuvid),
            "h264_qsv" => Ok(Self::H264Qsv),
            "hevc" => Ok(Self::Hevc),
            "hevc_cuvid" => Ok(Self::HevcCuvid),
            "hevc_qsv" => Ok(Self::HevcQsv),
            "libdav1d" => Ok(Self::Libdav1d),
            "av1_cuvid" => Ok(Self::Av1Cuvid),
            "av1_qsv" => Ok(Self::Av1Qsv),
            _ => Err(()),
        }
    }
}

/// Orders usable decoders by preference, keeping hardware decoders only when `verify` proves
/// they decode on this machine.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) async fn usable_decoders<F, Fut>(listed: Vec<Decoder>, verify: F) -> Vec<Decoder>
where
    F: Fn(Decoder) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let checks = listed.into_iter().map(|decoder| {
        let verified = decoder.is_hardware().then(|| verify(decoder));
        async move {
            match verified {
                Some(verified) => verified.await.then_some(decoder),
                None => Some(decoder),
            }
        }
    });
    let mut usable: Vec<Decoder> = futures_util::future::join_all(checks)
        .await
        .into_iter()
        .flatten()
        .collect();
    usable.sort_by_key(|decoder| decoder.preference());
    usable
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) fn encoder_from_str(value: &str) -> std::result::Result<Encoder, ()> {
    selected::encoder_from_str(value)
}
