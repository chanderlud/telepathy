use crate::engine::video::platform::codecs::usable_decoders;
use crate::engine::video::platform::{CapabilityCache, CapabilityProbe, Decoder, PlaybackConfig};
use crate::engine::video::{VideoCodec, VideoMediaDescriptor, VideoMediaFormat, VideoSource};
use crate::types::{
    Capabilities, VideoCapabilities, VideoCapabilityAvailability, VideoSourceCapability,
    VideoUnavailable,
};
use std::sync::atomic::{AtomicUsize, Ordering};

fn probe(send: VideoCapabilityAvailability, decoders: Vec<Decoder>) -> CapabilityProbe {
    let receive = if decoders.is_empty() {
        VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable)
    } else {
        VideoCapabilityAvailability::Available
    };
    CapabilityProbe::new(
        Capabilities {
            _decoders: decoders,
            ..Default::default()
        },
        VideoCapabilities {
            send,
            receive,
            send_sources: Vec::new(),
            receive_formats: Vec::new(),
        },
    )
}

#[tokio::test]
async fn found_runtime_is_probed_once_until_settings_refresh() {
    let cache = CapabilityCache::default();
    let probes = AtomicUsize::new(0);
    let counted = || async {
        probes.fetch_add(1, Ordering::SeqCst);
        probe(VideoCapabilityAvailability::Available, vec![Decoder::H264])
    };

    cache.current_with(counted).await;
    cache.current_with(counted).await;
    assert_eq!(
        probes.load(Ordering::SeqCst),
        1,
        "starts and offers reuse the probe"
    );

    cache.refresh_with(counted).await;
    cache.current_with(counted).await;
    assert_eq!(probes.load(Ordering::SeqCst), 2, "settings probe again");
}

/// FFmpeg comes without ffplay in some packages.
#[test]
fn one_of_the_two_programs_is_a_found_runtime() {
    use VideoCapabilityAvailability::{Available, Unavailable};
    let missing = || Unavailable(VideoUnavailable::RuntimeUnavailable);
    assert!(probe(Available, Vec::new()).found_runtime());
    assert!(probe(missing(), vec![Decoder::H264]).found_runtime());
    assert!(!probe(missing(), Vec::new()).found_runtime());
}

/// MEDIAX-02: settings can probe for many seconds, and a share or an offer has 15
/// seconds to start.
#[tokio::test]
async fn a_running_refresh_does_not_hold_up_queries() {
    let cache = CapabilityCache::default();
    let found =
        |decoder| async move { probe(VideoCapabilityAvailability::Available, vec![decoder]) };
    let before = cache.current_with(|| found(Decoder::H264)).await;
    let release = tokio::sync::Notify::new();
    let refresh = cache.refresh_with(|| async {
        release.notified().await;
        found(Decoder::Hevc).await
    });
    let mut refresh = std::pin::pin!(refresh);
    assert!(futures_util::poll!(&mut refresh).is_pending());

    let during = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        cache.current_with(|| async { unreachable!("the last result answers the query") }),
    )
    .await
    .expect("the query must not wait for the refresh");
    assert!(std::sync::Arc::ptr_eq(&before, &during));

    release.notify_one();
    let refreshed = refresh.await;
    let after = cache.current_with(|| found(Decoder::H264)).await;
    assert!(std::sync::Arc::ptr_eq(&refreshed, &after));
}

#[tokio::test]
async fn missing_runtime_is_probed_again_on_the_next_query() {
    let cache = CapabilityCache::default();
    let missing = || async {
        probe(
            VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable),
            Vec::new(),
        )
    };
    assert!(!cache.current_with(missing).await.found_runtime());

    let installed = cache
        .current_with(|| async {
            probe(VideoCapabilityAvailability::Available, vec![Decoder::Hevc])
        })
        .await;

    assert!(
        installed.found_runtime(),
        "installing FFmpeg needs no restart"
    );
}

#[tokio::test]
async fn verified_hardware_decoders_are_preferred_and_unverified_ones_dropped() {
    let listed = vec![
        Decoder::H264,
        Decoder::H264Cuvid,
        Decoder::H264Qsv,
        Decoder::Hevc,
        Decoder::HevcCuvid,
        Decoder::Libdav1d,
        Decoder::Av1Qsv,
    ];
    // This machine has Intel Quick Sync but no NVIDIA decoder.
    let usable = usable_decoders(listed, |decoder| async move {
        matches!(decoder, Decoder::H264Qsv | Decoder::Av1Qsv)
    })
    .await;

    assert_eq!(
        usable,
        [
            Decoder::H264Qsv,
            Decoder::Av1Qsv,
            Decoder::H264,
            Decoder::Hevc,
            Decoder::Libdav1d
        ]
    );
    let probe = probe(VideoCapabilityAvailability::Available, usable);
    let local = crate::types::ScreenshareConfig::default();
    for (codec, expected) in [
        (VideoCodec::H264, Decoder::H264Qsv),
        (VideoCodec::Hevc, Decoder::Hevc),
        (VideoCodec::Av1, Decoder::Av1Qsv),
    ] {
        assert_eq!(
            probe.prepare_receiver(VideoMediaDescriptor::display(codec, 1920, 1080), &local),
            Ok(PlaybackConfig::new(expected, 1280, 720)),
            "{codec:?}"
        );
    }
}

#[tokio::test]
async fn receiver_prefers_hardware_regardless_of_listing_order() {
    let probe = probe(
        VideoCapabilityAvailability::Available,
        vec![Decoder::Hevc, Decoder::HevcQsv, Decoder::HevcCuvid],
    );
    assert_eq!(
        probe.prepare_receiver(
            VideoMediaDescriptor::display(VideoCodec::Hevc, 3840, 2160),
            &crate::types::ScreenshareConfig::default()
        ),
        Ok(PlaybackConfig::new(Decoder::HevcCuvid, 1280, 720))
    );
}

#[test]
fn capabilities_represent_send_only_source_formats_without_boolean_ambiguity() {
    let format = VideoMediaFormat::MpegTs(VideoCodec::H264);
    let capabilities = VideoCapabilities {
        send: VideoCapabilityAvailability::Available,
        receive: VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable),
        send_sources: vec![VideoSourceCapability {
            source: VideoSource::Display,
            formats: vec![format],
        }],
        receive_formats: Vec::new(),
    };

    assert_eq!(
        capabilities.formats(VideoSource::Display),
        Ok(&[format][..])
    );
    assert_eq!(
        capabilities.receive,
        VideoCapabilityAvailability::Unavailable(VideoUnavailable::RuntimeUnavailable)
    );
}

#[test]
fn available_empty_capabilities_remain_distinct_from_unavailable() {
    let capabilities = VideoCapabilities {
        send: VideoCapabilityAvailability::Available,
        receive: VideoCapabilityAvailability::Available,
        send_sources: Vec::new(),
        receive_formats: Vec::new(),
    };

    assert_eq!(
        capabilities.formats(VideoSource::Display),
        Err(VideoUnavailable::SourceUnavailable(VideoSource::Display))
    );
    assert_eq!(capabilities.receive, VideoCapabilityAvailability::Available);
}
