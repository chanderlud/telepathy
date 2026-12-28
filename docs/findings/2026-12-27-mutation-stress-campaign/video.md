---
title: Mutation and stress campaign, video, overlay and Flutter bridge
date: 2026-12-27
module: telepathy-core
tags: [mutation-testing, stress, fuzzing, video-sessions, screenshare, ffmpeg, overlay, flutter-bridge]
problem_type: test-coverage
---

# Mutation and stress campaign: video, overlay and Flutter bridge

Base: `origin/master` a485f97b. Branch: `codex/msc-video`. Scope: `internal/video/`, `overlay.rs`,
`overlay/`, `flutter.rs`, `flutter/`, `types.rs`, `player.rs` and `lib.rs` in
`rust/telepathy-core/src/`. The rooms area covers `internal.rs` and `room_hash`.

**Draft.** The counts below were read at 03:20 UTC on 2026-12-28, while the first pass was running.
Processes on the machine stopped starting at about 04:00 UTC. Results from 03:55 UTC on are void and
have to be repeated. The last section lists what is missing.

## Findings

| ID | Kind | Severity | Status | One line |
|---|---|---|---|---|
| MS-VIDEO-01 | Bug | Medium | Fixed | Stored framerate, height and window size reach FFmpeg and ffplay without a check. Confirms MV2 |
| MS-VIDEO-02 | Security | Medium | Fixed | A peer that offers and stops shares fills an unbounded event queue |
| MS-VIDEO-03 | Bug | Low | Fixed | A share that is being prepared survives a control that should end it |
| MS-VIDEO-04 | Bug | Medium | Fixed | An overlay that is enabled during a call stays hidden |
| MS-VIDEO-05 | Bug | High | Fixed | The overlay leaks about 100 KiB for every frame it draws |
| MS-VIDEO-06 | Bug | Low | Fixed | The overlay's latency leaves its color range above 200 ms |
| MS-VIDEO-07 | Bug | Low | Fixed | Nothing records why a share failed |
| MS-VIDEO-08 | Bug | Low | Fixed | A ringtone with the extension `.WAV` is refused |
| MS-VIDEO-09 | Missing test | Medium | Added | No test ran a whole share, the bridge or the overlay |
| MS-VIDEO-10 | Weak tests | Low | Improved, not verified | Mutants of the session table, the call coordinator and the limits passed every test |
| MS-VIDEO-11 | Flaky test | Low | Open | Two overlay windows in one test process fail now and then under Wine |

### MS-VIDEO-01: stored values reach FFmpeg without a check

**Location.** `ScreenshareConfig::from` and `update_recording_config` in `types.rs`.

**Mechanism.** Loading brought only the bitrate into range. ffplay refuses a window side of 0 or
4294967295, and FFmpeg's `x11grab` refuses a framerate of 0 or 4294967295.

**Reproduction.** `stored_screenshare_values_that_ffmpeg_refuses_are_replaced` failed on the old code
with a framerate of 0.

**Fix.** c96bf055. [Write-up](../../solutions/runtime-errors/stored-screen-share-values-ffmpeg-refuses-2026-12-28.md).

### MS-VIDEO-02: a peer fills the queue of video events

**Location.** `VideoSessions::publish` in `video/mod.rs`, `session_video` in `video/call/mod.rs`.

**Mechanism.** Each admitted share publishes a start and an end. One task hands them to the frontend one
at a time, from a queue without a limit.

**Reproduction.** `a_peer_that_keeps_offering_shares_fills_no_queue_behind_a_stalled_frontend`. On the
old code the core still admitted a share after 501 had been offered and stopped behind a frontend that
answered nothing.

**Fix.** 67ebe77f. [Write-up](../../solutions/runtime-errors/shares-offered-faster-than-the-frontend-listens-2026-12-28.md).

### MS-VIDEO-03: an unreadable control leaves a preparation running

**Location.** `CallVideo::receive` in `video/call/mod.rs`.

**Mechanism.** The branch for unreadable controls ended sessions and local offers, and did not look at
the remote offer whose player was being prepared.

**Reproduction.** `an_unreadable_control_ends_a_share_that_is_still_being_prepared` got no answer on the
old code.

**Fix.** 178058c5. Same write-up as MS-VIDEO-02.

### MS-VIDEO-04, MS-VIDEO-05 and MS-VIDEO-06: the Windows overlay

**Location.** `overlay.rs`, `overlay/windows.rs` and `overlay/color.rs`.

**Reproduction.** The overlay was built for `x86_64-pc-windows-msvc` in a small crate and run under Wine
9.0. None of this ran on Windows itself.

- Hidden: `the_window_of_an_overlay_enabled_during_a_call_is_visible` failed on the old code.
- Leak: 200 frames added 21 to 23 MiB in each of four rounds before the fix, and at most 64 KiB after. A
  separate program showed that a font added from memory costs 100 KiB even if its collection is deleted.
  There is no committed test for the leak.
- Color: `the_color_runs_from_green_over_yellow_to_red_and_stays_red` got `0xffe90057` for a fraction of
  1.5.

**Fix.** caa6ab12, 4b574522 with 0d306b2d, and 11d19e81.
[Write-up](../../solutions/ui-bugs/windows-overlay-hidden-leaking-and-miscolored-2026-12-28.md).

### MS-VIDEO-07: a failed share leaves no record

**Location.** `CallVideo::launch` in `video/call/mod.rs`.

**Reproduction.** `a_capture_that_is_killed_fails_the_share_for_both_peers` found no record on the old
code.

**Fix.** "fix(core): log why a screen share failed".
[Write-up](../../solutions/runtime-errors/failed-shares-left-no-trace-2026-12-28.md).

### MS-VIDEO-08: `.WAV` is refused

**Location.** `load_ringtone` in `player.rs`.

**Reproduction.** `a_ringtone_can_have_an_upper_case_extension` failed on the old code. That the Windows
file picker offers such files was not tried.

**Fix.** 64c13680. [Write-up](../../solutions/runtime-errors/ringtone-with-an-upper-case-extension-2026-12-28.md).

### MS-VIDEO-11: two overlay windows in one process

Run with all tests in one process, 7 of 23 runs under Wine failed because a window did not exist. Run in
a process of its own, each of the two window tests passed 25 of 25 times. nextest runs every test in its
own process. The cause is not known.

## Mutation

cargo-mutants 27.1.0 with nextest, no retries, on the unit tests without the `flutter` feature. The tree
was 1d4ebbbd, so the tests added after it did not take part. "Old" means that a test from a485f97b
caught the mutant, and "new" that only tests of this branch did.

| File | Old | New | Missed | Unviable | State |
|---|---|---|---|---|---|
| `video/mod.rs` | 58 | 1 | 11 | 32 | complete |
| `video/call/mod.rs` | 21 | 7 | 12 | 16 | in progress |
| `video/transport/mod.rs` | | | | | not read |
| `video/platform/` | | | | | not read |
| `types.rs` | 31 | 35 | 4 | 23 | complete |
| `player.rs` | 0 | 15 | 7 | 2 | complete |
| `overlay.rs` | 0 | 20 | 32 | 0 | complete, without `start_overlay` and `controller` |
| `overlay/color.rs` | 0 | 38 | 4 | 2 | complete |
| `overlay/error.rs` | 0 | 0 | 5 | 0 | complete |
| `overlay/windows.rs` | | | | | nothing generated on Linux |
| `lib.rs` | 0 | 0 | 0 | 1 | complete, without `JNI_OnLoad` |
| `flutter.rs`, `flutter/` | | | | | not run, about 90 mutants |

What is known about the survivors. "Covered" names tests that were written for them and pass. No mutant
has been run against those tests yet.

- `video/mod.rs`: 7 covered by c7da9c91. 4 equivalent: a control body or preamble near 512 bytes is
  refused by a later check or cannot be produced.
- `video/call/mod.rs`: 11 covered by d781f1c5. `<` and `<=` differ only if the deadline is the same
  instant.
- `types.rs`: 3 set the relays, the address lookup and the TLS configuration, which the integration suite
  uses. 1 is the variant for mobile and web.
- `player.rs`: 3 are the web variant. 4 forward to the audio player and are open.
- `overlay/color.rs`: 4 equivalent. Both opacities are 255, and the parts of a color share no bits.
- `overlay.rs`, `overlay/error.rs`: Windows code that Linux does not compile, or calls that do nothing on
  Linux.

20 mutants of the Windows code in `overlay.rs` were made by hand and run under Wine, one test per
process. 14 were caught. Of the 6 missed, 3 change how the screen size is computed and need a monitor
that does not start at 0. 2 only cause calls on a window that is hidden or closed. Removing `redraw` is
open, because no test looks at what is drawn.

## Stress and fuzzing

| Run | Result |
|---|---|
| Whole shares (`shares.rs`), 15 rounds of 5 tests | 75 passed |
| The restart test alone, 150 rounds | 8 failed. The test read a script's file before the script had written it |
| Whole shares after that repair, 60 rounds of 6 tests | 360 passed |
| Preamble slots, silent streams and waiting sessions, 40 rounds | 40 rounds passed |
| 32 tasks opening refused streams during a call | 169 streams, slowest stop 2 ms, chat 1.2 ms. Not committed |

cargo-fuzz 0.13.2 ran in a copy of the repository that exposes the parsers, with 10 minutes per target.

| Target | Executions | Result |
|---|---|---|
| Preamble, with split reads | 11,051,660 | no crash |
| Video controls | 9,785,458 | no crash |
| Stored settings | 27,707,940 | no crash |
| Media frames | 1,045 | stopped on a mistake in the target. The repeat was not read |
| FFmpeg listings | 46,892 | stopped on a mistake in the target. The repeat was not read |

The media target compared the codec with a second parser. The codec takes the end of a stream right after
a frame header for a clean end, and the second parser did not. The listing target did not expect one name
to be both an encoder and a decoder.

## Older findings

video_transport-1 is fixed as MEDIA-01, and video_transport-2 to -4 are accepted. The reasons are in the
[scope document](../2026-12-01-core-race-hunt/video_transport.md).

## Not covered yet

- The rest of the first mutation pass, the `flutter` feature, and the second stage of the survivors
  against the slow tests and the integration suite.
- The integration suite, Clippy and the binding check on the final tree.
- The overlay on Windows, and capture with a real device. No capture device of Linux is supported.
