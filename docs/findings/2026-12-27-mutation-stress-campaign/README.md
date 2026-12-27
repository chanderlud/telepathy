# Mutation and stress campaign, 2026-12-27

The campaign tests the code at `a485f97b` by changing it in small ways and checking that a test notices, and by running it under hostile input, forced timing and repetition. It covers every non-generated component. The generated files `rust/telepathy-core/src/frb_generated.rs`, `lib/core/rust/` and `*.freezed.dart` are left out.

## Areas

| Area | Components | Record |
| --- | --- | --- |
| calls | `telepathy-core`: `call/`, `session/`, `messages.rs`, `error.rs` | `calls.md` |
| rooms | `telepathy-core`: `room/`, `directory/`, `runtime/`, `internal.rs`, `frontend_events.rs`, `callbacks.rs` | `rooms.md` |
| audio | `telepathy-audio`, and `media/` in `telepathy-core` | `audio.md` |
| video | `telepathy-core`: `video/`, `overlay`, `flutter`, `types.rs`, `lib.rs` | `video.md` |
| flutter | `lib/` and `test/` | `flutter.md` |
| tooling | `telepathy-cli`, `system-tests/`, `.github/scripts/`, `scripts/`, `web/`, `rust_builder/` and the platform runners | `tooling.md` |

## Baseline

Run at `a485f97b` on Linux with nextest retries turned off.

| Suite | Result |
| --- | --- |
| Rust main suite | 474 passed, 2 skipped |
| Core integration suite | 345 passed |
