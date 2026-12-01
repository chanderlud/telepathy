//! Race-hunt reproductions: video_transport scope.
//! See docs/findings/2026-12-01-core-race-hunt/video_transport.md
//!
//! No reproduction landed here. The offer/Ready/worker/stream paths cannot be reached from
//! this harness on Linux: `RecordingConfig::capture_input` has no Linux capture device, so
//! `ScreenshareConfig::update_recording_config` always fails and no core can ever send an
//! offer. The findings doc records what was refuted by reading, what remains suspected, and
//! the harness recipe (recording callbacks + configured screenshare) a fix agent needs once a
//! sender can run headlessly.
