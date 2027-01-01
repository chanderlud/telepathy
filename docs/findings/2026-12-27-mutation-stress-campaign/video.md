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

The mutants are those of the code at 2e7cdfcc. The commits after it change tests and documents, and fix
MS-VIDEO-13 and MS-VIDEO-14, whose code is not in the counts. Runs from 03:55 to 08:04 UTC on 2026-12-28
were lost to a fault of the machine and are not used.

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
| MS-VIDEO-10 | Weak tests | Low | Improved | Mutants of the session table, the call coordinator, the FFmpeg adapter and the limits passed every test |
| MS-VIDEO-11 | Flaky test | Low | Explained, no change | Several overlay windows in one process sometimes fail under Wine |
| MS-VIDEO-12 | Bug | Low | Fixed | A disabled overlay keeps the handle of its closed window |
| MS-VIDEO-13 | Bug | Low | Fixed | The overlay's limit of one update per 10 ms has no effect |
| MS-VIDEO-14 | Bug | Low | Fixed | An overlay that is disabled while its window opens leaves the window behind |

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

**Fix.** 240e24d0.
[Write-up](../../solutions/runtime-errors/failed-shares-left-no-trace-2026-12-28.md).

### MS-VIDEO-08: `.WAV` is refused

**Location.** `load_ringtone` in `player.rs`.

**Reproduction.** `a_ringtone_can_have_an_upper_case_extension` failed on the old code. That the Windows
file picker offers such files was not tried.

**Fix.** 64c13680. [Write-up](../../solutions/runtime-errors/ringtone-with-an-upper-case-extension-2026-12-28.md).

### MS-VIDEO-10: weak tests

Tests that existed or were added earlier in the campaign let these changes pass. Each has a test now that
fails on it.

| Change | Test |
|---|---|
| A stop reports the end before the player or FFmpeg has exited | `an_offer_that_follows_a_stop_waits_for_the_stopping_player` |
| A share that ends cleanly resets its stream, so the receiver reports a failure | `a_share_that_is_over_or_stopped_finishes_its_stream` |
| A capture that ends cleanly counts as failed | `a_capture_that_ends_by_itself_or_is_stopped_is_no_failure` |
| A hardware decoder is used although it does not work | the share tests, whose `ffplay` lists such a decoder |
| Hardware frames are not downloaded for a software encoder | `desktop_duplication_downloads_frames_for_a_software_encoder` |
| FFmpeg without ffplay is probed again for every share | `one_of_the_two_programs_is_a_found_runtime` |
| The bridge drops a setting, an answer, a hang-up or a contact | three tests in `flutter.rs` |
| The app's console gets no records of the core | `test/core/log_stream_test.dart` |
| The overlay stops painting | `a_visible_overlay_is_painted_again_and_again`, on Windows |

The bridge tests read the settings from `TelepathyHandle`, so its fields `audio` and `runtime` are
`pub(crate)` now.

### MS-VIDEO-11: several overlay windows in one process

**Location.** The tests in `overlay.rs`, when `cargo test` runs them as threads of one process under Wine.

**Mechanism.** Every overlay registers the same window class. When several threads do so for the first time
at once, `CreateWindowExW` can fail with "Class does not exist", although `RegisterClassW` has returned.
The reason inside Wine was not looked up.

**Evidence.** A program opened five overlays at once.

| Situation | Result |
|---|---|
| Class not registered before | windows failed in 3 of 18 and 6 of 25 processes |
| The same for 18 rounds in one process | 3 windows failed, all in the first round |
| Class registered by an earlier overlay | 20 of 20 processes without a failure |
| One overlay, enabled and disabled 400 times in each of 3 processes | no failure |

Two more processes of the first row did not finish within 60 seconds. They started while another run still
used the same Wine prefix, and none of the 25 later ones did this.

**Assessment.** The production code is not at fault. The app has one overlay, and normally opens one window
at a time. Two open together only if the overlay is disabled and enabled again while its window opens, see
MS-VIDEO-14. The tests are not at fault either, because nextest gives each a process of its own. Windows
itself was not tried.

### MS-VIDEO-12: a disabled overlay keeps its window's handle

**Location.** `Overlay::_disable` in `overlay.rs`.

**Mechanism.** `disable` closed the window and kept its handle, which Windows can give to another window.
`enable` marks the overlay as enabled before the new window exists. If a call is running, the overlay's task
can move or redraw the old handle in between. This was found by reading, and nobody has seen it.

**Reproduction.** `the_window_moves_with_the_overlay_and_closes_when_it_is_disabled` found the handle
131156 instead of 0 on the old code, under Wine.

**Fix.** 2e7cdfcc. Same write-up as MS-VIDEO-04.

### MS-VIDEO-13: the overlay's rate limit has no effect

**Location.** `Overlay::controller` in `overlay.rs`.

**Mechanism.** The limit is a Tokio interval of 10 ms, which by default makes up for missed ticks at once. The
task takes at most one tick for each update and none while the overlay is hidden, so there are always
missed ticks and it never waits.

**Evidence.** The reviewer measured the interval alone. After a pause of 300 ms it let 41 ticks through in
the next 100 ms, and 11 with `MissedTickBehavior::Delay`. On the overlay itself,
`moves_that_come_at_once_after_a_pause_are_merged` made all 50 moves at once on the old code, under Wine.

**Impact.** Small. The app moves the overlay once for each frame of a drag, and pending requests are merged.
Outside the settings page only the redraw of each second is left.

**Fix.** a951aab3 delays missed ticks, for the redraw of each second too. With a working limit alone, the
redraws missed in a pause wait their turn ahead of a move, and 1 of 10 runs of the test failed for it. With
both, 40 of 40 passed.

### MS-VIDEO-14: a window opens after its overlay was disabled

**Location.** `Overlay::enable` and `Overlay::disable` in `overlay.rs`. Found in the review of 2e7cdfcc.

**Mechanism.** `enable` waits for its window to open. A `disable` in between had no window to close, and
`enable` then kept the new one. It stayed hidden with its thread, and the next `enable` opened another. If
that `enable` came before the first window had opened, the second handle replaced the first one.

**Trigger.** Three clicks on the button of the settings page while the window opens. It waits for `enable`
before it offers to disable the overlay, but a second click calls `enable` again, which returns at once. This
was found by reading and not tried in the app.

**Reproduction.** `switching_the_overlay_while_its_window_opens_leaves_no_second_window`, under Wine. The old
code kept a window after `disable`. Checking only whether the overlay is still enabled passed that part and
left two windows when an `enable` followed at once.

**Fix.** c8175a14. A lock covers `disable` and the end of `enable`. A window that has opened is kept only if
the overlay is enabled and has no other. Passed 10 of 10 runs of 10 rounds. Same write-up as MS-VIDEO-04.

## Mutation

cargo-mutants 27.1.0 made the list. All mutants that allow it were put into one build, where an environment
variable selects one. Each ran against the tests that reach it, one process per test and without retries.
First came the unit tests with the `flutter` feature, then the integration tests. A failure counted only
if the same test passed twice without the mutant.

"Old" are mutants that a test of a485f97b catches, "new" those that only tests of this branch catch.
"Timed out" ones are part of these. "Not run" is code that Linux does not compile or no test here can reach.

| File | Generated | Old | New | Timed out | Missed | Not run | Unviable |
|---|---|---|---|---|---|---|---|
| `flutter.rs` | 48 | 0 | 37 | 0 | 0 | 1 | 10 |
| `flutter/logging.rs` | 28 | 10 | 11 | 1 | 2 | 2 | 3 |
| `flutter/utils.rs` | 14 | 0 | 10 | 0 | 0 | 4 | 0 |
| `video/call/mod.rs` | 58 | 22 | 19 | 0 | 1 | 0 | 16 |
| `video/mod.rs` | 102 | 63 | 5 | 0 | 4 | 0 | 30 |
| `video/platform/desktop_ffmpeg.rs` | 73 | 43 | 14 | 0 | 1 | 5 | 10 |
| `video/platform/mod.rs` | 75 | 25 | 28 | 2 | 0 | 0 | 22 |
| `video/platform/unsupported.rs` | 4 | 2 | 0 | 0 | 0 | 0 | 2 |
| `video/transport/mod.rs` | 31 | 18 | 5 | 0 | 0 | 0 | 8 |
| `lib.rs` | 2 | 0 | 0 | 0 | 0 | 1 | 1 |
| `overlay.rs` | 57 | 0 | 30 | 0 | 3 | 24 | 0 |
| `overlay/color.rs` | 44 | 0 | 38 | 0 | 4 | 0 | 2 |
| `overlay/error.rs` | 5 | 0 | 0 | 0 | 0 | 5 | 0 |
| `player.rs` | 24 | 5 | 10 | 1 | 1 | 6 | 2 |
| `types.rs` | 93 | 47 | 22 | 0 | 0 | 1 | 23 |
| **All** | 658 | 235 | 229 | 4 | 16 | 49 | 129 |

So the old tests catch 235 of 529 mutants that compile, and all tests catch 464. For 8 of the new ones, more
than 100 integration tests reach the mutant and were not run, so the old suite may catch some of them.

- 16 constants and other places that one build cannot hold were changed by hand, one at a time. 15 are
  caught and one does not compile.
- 6 mutants of `flutter/logging.rs` are caught only by the Dart test, which ran against the same build.
- `internal.rs` and `room_hash` belong to the rooms area.

### Missed

| Mutants | Reason |
|---|---|
| `overlay.rs`, 3 in `hide` | Hiding does nothing on Linux. Under Wine 2 are caught. The third only hides a window that is hidden or closed |
| `overlay/color.rs`, 4 | Equivalent. Both opacities are 255, and the parts of a color share no bits |
| `video/mod.rs`, 4 | Equivalent. A body or preamble around 512 bytes is refused by a later check or cannot be produced |
| `video/call/mod.rs`, `<` and `<=` | Differ only if the deadline is the same instant |
| `video/platform/desktop_ffmpeg.rs`, `capture_devices` | Equivalent. The mutant is the same code |
| `player.rs`, `host` | Equivalent. The default host is what the player uses |
| `flutter/logging.rs`, `DailyTraceFile::flush` | Equivalent. The file has no buffer |
| `flutter/logging.rs`, `flush_lines` | Equivalent. The subscriber writes whole records, so no rest is left over |

### Not run

| Mutants | Reason |
|---|---|
| `overlay.rs`, 24, `overlay/error.rs`, 5, and `capture_devices`, 5 | Windows |
| `lib.rs`, 1 | Android |
| `player.rs`, 3, and `types.rs`, 1 | The variants for the browser and for phones |
| `flutter.rs`, `list_devices` | One call to the audio code. The effect needs an output device |
| `player.rs`, 3 | One call each to the audio code. Covered since by the [sound tests](#lines-that-no-test-ran) |
| `flutter/logging.rs`, 2 | `flush`, which the subscriber does not call |
| `flutter/utils.rs`, 4 | `room_hash`, covered by the rooms area |

20 mutants of the Windows code in `overlay.rs` were made by hand and run under Wine, one test per process. 15
are caught. Of the other 5, 3 change how the screen size is computed and need a monitor that does not start
at 0. 2 cause calls on a window that is hidden or closed. The errors and `capture_devices` on Windows were
not run.

## Lines that no test ran

The audio area added these tests after the areas were merged, for lines that the coverage run at
`75c4b004` showed. "After" is for `9dff6a97`, except for `flutter/logging.rs`, which was not
measured again.

| File | Before | After | What runs now |
|---|---|---|---|
| `player.rs` | 12 | 0 | Sounds on ALSA streams that write to pipes: volume, selected card, cancel, a file that cannot be played, no sound card |
| `types.rs` | 23 | 13 | `ScreenshareConfig::new` with stored, damaged and no settings. It asks FFmpeg in advance |
| `overlay.rs` | 23 | 0 | The overlay on a platform without one. `_move_overlay` had an empty variant there that nothing called, and it is removed |
| `flutter/logging.rs` | 9 | 9 | Nothing new, see below |

| Lines left | Reason |
|---|---|
| `types.rs`, seven `derive` lines | The report counts them wrongly, or nothing uses them. Six of seven mutants of the derived formats compile, and all six are caught. `VideoRole` is never sent or stored |
| `types.rs`, the end of `prepare_video_sender` | Linux has no supported capture device, so the check before it always refuses |
| `flutter/logging.rs`, `flush` and the rest of a line | The subscriber never flushes and writes whole records |
| `flutter/logging.rs`, a blank line and the send to Dart | A record has no blank line of its own. Only a Dart stream can receive, and `log_stream_test.dart` covers it |

14 mutants made by hand in these three files: 13 are caught, one does not compile. Two of them
survived at first:

- **The order of the video codecs.** Peers send the codec as a number, and the fixed samples hold
  only one codec. `each_video_codec_and_reason_keeps_its_number` now covers all of them.
- **A cancel that does nothing.** The first version of the new sound test took the silence after an
  earlier sound for the end of the next one.

## Stress and fuzzing

| Run | Result |
|---|---|
| Whole shares (`shares.rs`), 15 rounds of 5 tests | 75 passed |
| The restart test alone, 150 rounds | 8 failed. The test read a script's file before the script had written it |
| Whole shares after that repair, 60 rounds of 6 tests | 360 passed |
| Preamble slots, silent streams and waiting sessions, 40 rounds | 40 rounds passed |
| 32 tasks opening refused streams during a call | 169 streams, slowest stop 2 ms, chat 1.2 ms. Not committed |
| Video and frontend tests of the integration suite, `--stress-count 10` | 10 rounds of 10 tests passed |
| Unit tests of this area, `--stress-count 10` | 10 rounds of 118 tests passed |

cargo-fuzz 0.13.2 ran in a copy of the repository that exposes the parsers. No target found a fault.

| Target | Executions | Time |
|---|---|---|
| Preamble, with split reads | 11,051,660 | 10 min |
| Video controls | 9,785,458 | 10 min |
| Stored settings | 27,707,940 | 10 min |
| Media frames | 8,731,404 | 20 min |
| FFmpeg listings | 1,563,221 | 6 min 41 s |

The first runs of the last two stopped on mistakes in the targets. The media target compared the codec with
a second parser, which did not take the end of a stream right after a frame header for a clean end. The
listing target did not expect one name to be both an encoder and a decoder. The runs in the table are the
repeats, which ended at 03:30 and 03:36 UTC, before the fault.

## Lines that no test ran

A line coverage run of the main and the core integration suite at `75c4b004` left 30 production
lines without a hit in `video/call/mod.rs` and 8 in `video/platform/desktop_ffmpeg.rs`. The calls
area closed them in `718e5ce1`. The same run after it counts 403 of 410 lines in
`video/call/mod.rs` (380 before) and 378 of 385 in `desktop_ffmpeg.rs` (377). Every line of the
first run is below, with the test that runs it now or the reason why none does.

`video/call/mod.rs`, with the tests in `video/call/tests.rs`:

| Lines | What they do | Result |
|---|---|---|
| 70 | a stop whose call closes while the stop waits for room in the call's command queue | not covered: the queue has to be full when the call ends. The line gives the answer of line 62 above it |
| 263 | a start that nobody waits for any more | `a_start_nobody_waits_for_offers_nothing` |
| 266, 267 | a second share of the display | `a_second_share_of_the_display_is_refused_while_the_first_is_offered` |
| 272 to 276 | an offer that cannot be queued | `a_share_whose_offer_cannot_be_sent_fails_and_ends_its_session`: the user hears `Failed` and the session ends |
| 289 to 295 | the user leaves while the offer is made | `a_share_given_up_while_it_is_offered_is_withdrawn`: the test holds the session table for that moment, and the peer reads the offer and its stop |
| 315, 321 | a second stop of a share that is still ending | `a_second_stop_of_a_share_that_is_still_ending_finds_nothing_to_stop`, on a single-threaded runtime so that the player cannot exit between the two stops |
| 361 to 364 | a `Ready` for a session that has no offer | cannot run: offers and their sessions change together, and the lines guard that |
| 401 to 404 | an offer of an impossible size | `an_offer_of_an_impossible_size_is_rejected_before_any_preparation` |
| 407 | an offer that is repeated after its admission | `an_offer_repeated_after_its_admission_is_answered_as_ready_again` |
| 471 | a session that was admitted while its own preparation ran | cannot run: one offer is prepared at a time, and only the end of that admits a receiving session |
| 488 | a share that is stopped between its admission and the start of its player | `a_share_stopped_before_its_player_starts_is_refused`: the stop queues for the session table behind the admission |
| 534 | a worker that ends without a word about its start | cannot run: both workers report their start before they return, so only a panic drops it |
| 618 | the call ends as the capture has been probed | `a_start_whose_call_ends_as_its_preparation_finishes_finds_no_session` |

`video/platform/desktop_ffmpeg.rs`:

| Lines | What they do | Result |
|---|---|---|
| 123 to 125 | a test of the configuration that FFmpeg does not finish | not covered: needs an FFmpeg that hangs for 15 seconds, and the program's name is fixed |
| 208 | FFmpeg cannot be started for the decode probe | not covered: needs a machine without FFmpeg |
| 214 | the probe's decoder has no input | cannot run: the command always pipes it |
| 282 | ffplay lists no decoders | not covered: needs a machine without ffplay |
| 368 | the encoder's format is missing from the formats that can be sent | cannot run: one probe gives both lists, and every encoder on the first puts its format on the second |
| 374 | a height within the limit whose 16:9 width is past it | `a_saved_height_whose_width_does_not_fit_is_rejected` |

Four hand-written mutants are in the `select!` bodies of `video/call/mod.rs`, 9084 to 9087 in the
[table of the calls area](calls.md#mutants-in-macro-bodies). Three are caught. The fourth removes the
deadline of a playback preparation and is not covered: the probes inside a preparation have limits of
5 and 10 seconds, so only the wait for an earlier share of the same source can outlast the 15 seconds.

At `718e5ce1` the main suite passed with 698 tests and the core integration suite with 409, and the
new tests passed ten rounds in a row.

## Checks on the final code

At 6271f4e3, without retries. The last three rows are for a951aab3, which changes only `overlay.rs`.

| Check | Result |
|---|---|
| `cargo fmt`, Clippy for `telepathy_core` with all targets and features | clean |
| Main suite | 526 passed, 2 skipped |
| Core integration suite | 345 passed |
| Bindings generated again | no difference |
| `flutter analyze` and `flutter test test` | clean, 612 passed, 2 skipped |
| The overlay's tests that open windows, under Wine | 7 passed |
| `cargo fmt`, Clippy as above, and the bindings generated again | clean, no difference |
| Unit tests of video, overlay and bridge, `--stress-count 10` | 10 rounds of 112 tests passed |

## Older findings

video_transport-1 is fixed as MEDIA-01, and video_transport-2 to -4 are accepted. The reasons are in the
[scope document](../2026-12-01-core-race-hunt/video_transport.md).

## Not covered

- The overlay on Windows itself. Wine 9.0 stood in for it.
- Capture from a real screen, playback on a real window and hardware codecs. No capture device of Linux is
  supported, so scripts stand in for FFmpeg and ffplay.
- Sounds on a real sound card. ALSA's `file` and `null` plugins stand in for one.
