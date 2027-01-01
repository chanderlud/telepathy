---
title: A Damaged Screen Share Setting Broke Every Share
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core screen share settings
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "Every received share fails right after it was accepted"
  - "Every share fails, and saving the settings again reports an invalid configuration"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/types/screenshare.rs
tags: [screenshare, settings, ffmpeg, validation]
---

# A Damaged Screen Share Setting Broke Every Share

Finding: [MS-VIDEO-01](../../findings/2026-12-27-mutation-stress-campaign/video.md).

## Problem

Loading the stored screen share settings brought the bitrate into range and passed the framerate, the
capture height and the size of the playback window to FFmpeg and ffplay as they were. ffplay exits at
once for a width or height of 0 or above 2147483647. The settings page has no control for the capture
height or the window size, so the user could not repair either.

## Solution

`ScreenshareConfig::from` limits the framerate to 1 through 240, drops a capture height outside 1
through 16384, and uses the default window when either side of the stored one is out of range.
`update_recording_config` refuses a framerate or height outside the same ranges by name. Before that, a
height of 0 could pass FFmpeg's test run and then be refused by every share.

## Test coverage

- `stored_screenshare_values_that_ffmpeg_refuses_are_replaced` in `types/tests.rs`.
- `a_video_setting_out_of_range_is_refused_by_name_and_keeps_the_settings` in `types/tests.rs`.
- The `settings` fuzz target of the campaign checks the ranges for arbitrary stored bytes.
