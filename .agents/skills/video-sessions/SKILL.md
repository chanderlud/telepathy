---
name: video-sessions
description: Invariants, wire rules and tests for Telepathy video sessions such as screenshare. Use when changing video code in telepathy-core, how the call controller drives it, or Flutter video state.
---

# Video Sessions

The reasoning behind these rules is in
[the teardown pattern](../../../docs/solutions/architecture-patterns/joined-video-session-teardown.md),
[the control envelope pattern](../../../docs/solutions/architecture-patterns/video-control-envelope.md), and
[capability probing](../../../docs/solutions/architecture-patterns/adapter-safe-video-capabilities.md).

## Map

- `engine/video/sessions/`: `VideoSessions`, the per-peer session table.
- `engine/video/control.rs`: the wire types and `VideoEnvelope`. `preamble.rs` and `descriptor.rs` hold the start of a media stream and its format.
- `engine/video/call/`: `CallVideo`, the per-call coordinator driven by the direct call controller. `requests.rs` holds the video start and stop requests on `CallPorts`.
- `engine/call/port.rs`: the call's port and `CallPorts`, which public requests use to find it. Video requests reach `CallVideo` only through the port of the call that owns the slot.
- `engine/video/transport/mod.rs`: media streams, preambles, and `InboundStreams` routing.
- `engine/video/platform/`: the compile-time adapter (`desktop_ffmpeg/` or `unsupported.rs`), `CapabilityCache`, decoder preference.
- `engine/call/controller/tests/` covers native direct calls that need private session setup. It builds a real `TelepathyHandle` and runs one session through the handle's `Sessions`.
- Flutter: `StateController.videoLifecycle` and `CallControls`.

## Invariants

- One session per (role, source) per peer. Sending and receiving the same source at once is allowed.
- A session keeps its place until its worker joins; every session emits exactly one Terminal event.
- Install workers only through `VideoSessions::install`; never spawn a video worker directly.
- The session deadline in `CallVideo::launch` is the only startup timer. Do not add timeouts inside workers or adapters.
- Every incoming uni stream goes through `InboundStreams`. Register a receiver with `expect` before sending Ready.
- A worker that ends without a local stop sends Stop to the peer through `VideoAction::Ended`.
- At call end the controller closes the port and answers queued commands (`CallVideo::close_commands`), then `CallVideo::shut_down` drops playback preparation, ends unanswered offers and joins every worker before audio stops.
- Flutter state comes only from lifecycle events. Do not add polling or snapshot APIs.

## Changing the wire

- Never change `VideoEnvelope` fields or the `ProtocolMessage::Video` variant position.
- Add or change control bodies (`VideoMessage`, descriptor, reject reasons) and bump `VIDEO_PROTOCOL_REVISION`.
  Older peers then reject the offer or end only that session.
- Changing `ProtocolMessage` itself is a session protocol break: bump the ALPN (`telepathy/session/N`).
- Add tests for a body the previous revision cannot read (see `unreadable_bodies_stay_scoped_to_their_session`).

## Capabilities

- Read capabilities through `ScreenshareConfig`'s cache. Only the settings page refreshes it.
- Hardware decoders count only after `decodes_probe_frame` succeeds; preference is NVIDIA, then Quick Sync, then software.

## Conventions

- Import video types at the top of the file (`use crate::engine::video::VideoWorkerStartup;`) instead of spelling
  inline paths such as `crate::engine::video::VideoWorkerStartup::Failed`. Rename an import only to resolve a conflict.
- Keep video modules `pub(crate)`; test internals with in-crate tests, not feature-gated visibility.

## Tests

```sh
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --no-default-features --features native --lib -E 'test(/video/)'
cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing media::video_sessions::
flutter test test/controllers/state_controller_test.dart test/widgets/call/call_controls_test.dart
```

After changing the public API, use the `frb-bindings` skill.
