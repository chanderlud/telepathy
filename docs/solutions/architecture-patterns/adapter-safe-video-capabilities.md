---
title: Adapter-Safe Video Capabilities Separate Runtime Truth From Configuration
date: 2026-07-30
last_updated: 2026-11-29
category: docs/solutions/architecture-patterns/
module: telepathy-core video platform
problem_type: architecture_pattern
component: tooling
severity: high
applies_when:
  - A target-specific adapter exposes serializable device or codec settings
  - A compiled adapter has target-dependent command implementations
  - Receiver playback must match a negotiated media format
related_components:
  - flutter-rust-bridge
  - testing-framework
tags: [video-sessions, capabilities, platform-adapters, ffmpeg, configuration]
---

# Adapter-Safe Video Capabilities Separate Runtime Truth From Configuration

## Context

Generic video sessions retain serializable internal `Device`, `Encoder`, and `Decoder` values, but a stored value does not prove that the current target can run it. The selected adapter must report what this runtime can actually start or receive.

## Guidance

Select one private adapter at compile time in `rust/telepathy-core/src/internal/video/platform/mod.rs`: the desktop FFmpeg adapter for Windows, macOS, and Linux, or the unsupported adapter elsewhere. Keep the coordinator and public contract independent of that selection.

Probe once and cache the result in `CapabilityCache`, owned by `ScreenshareConfig`. The cache is warmed when the configuration loads, so starting a share or answering an offer never waits for FFmpeg. The settings page refreshes it. A probe that found no FFmpeg runtime is not kept, so installing FFmpeg takes effect without a restart.

On Windows, the adapter checks the installed FFmpeg demuxers and filters for GDI and Desktop Duplication capture. It checks the encoder listing for send and the ffplay decoder listing for receive. Each command has a deadline and must exit successfully.

FFmpeg lists hardware decoders (`*_cuvid`, `*_qsv`) whenever it was built with them, even on machines without that hardware. The probe keeps a hardware decoder only after it decodes an embedded one-frame sample (`platform/samples`). Receivers then choose the most preferred usable decoder for the codec: NVIDIA, then Intel Quick Sync, then software (`h264`, `hevc`, `libdav1d`).

Sender preparation checks the saved recording configuration against that snapshot and keeps the selected configuration through Ready. Receiver preparation selects a decoder and the local window dimensions before accepting the offer. The media descriptor can carry unspecified dimensions until capture yields its first frame.

## Why This Matters

Configuration is stable enough to save and present later. Capability is a statement about the current binary, target, installed FFmpeg components, and implemented command paths. Combining them can advertise a mode that cannot start, then turn a user action or restored setting into a panic or a false success.

Keeping the distinction inside the adapter lets the generic session lifecycle remain target-neutral while still reporting precise typed outcomes to native and Flutter callers.

## When to Apply

- A target-specific implementation compiles on more targets than it fully supports.
- Device, encoder, decoder, permission, or binary availability can change after settings are stored.
- A receiver must choose a local implementation compatible with peer-negotiated media.

## Examples

The adapter keeps unavailable configuration on the typed path rather than starting a process:

```rust
if !capabilities.encoders.contains(&config.encoder)
    || !capabilities.devices.contains(&config.device)
{
    return Err(VideoUnavailable::ConfigurationUnavailable);
}
```

The [desktop adapter tests](../../../rust/telepathy-core/src/internal/video/platform/desktop_ffmpeg.rs) cover backend discovery, stale settings, local window sizing, process exit, readiness, and the embedded decode samples. The [platform tests](../../../rust/telepathy-core/src/internal/video/platform/mod.rs) cover unsupported targets, caching, and decoder preference.

## Related

- [Joined Video Session Teardown Keeps Slots Safe for Reuse](joined-video-session-teardown.md) covers lifecycle ownership after a session has started.
- The generic video-session implementation plan is `docs/plans/2026-07-17-001-refactor-generic-video-sessions-plan.md`.
