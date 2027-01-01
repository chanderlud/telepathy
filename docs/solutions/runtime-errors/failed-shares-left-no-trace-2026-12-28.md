---
title: A Failed Screen Share Left Nothing in the Trace
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core video sessions
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "The app says that a share failed, and the trace file has no record of it"
root_cause: missing_error_handling
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/video/call/
tags: [video, screenshare, ffmpeg, logging]
---

# A Failed Screen Share Left Nothing in the Trace

Finding: [MS-VIDEO-07](../../findings/2026-12-27-mutation-stress-campaign/video.md).

## Problem

A session's worker returns why it ended, for example the exit status of FFmpeg. `CallVideo::launch`
turned that into `Failed` and discarded the error.

## Solution

The error is logged. A failed capture is a warning, which release builds keep. A failed playback is
logged at debug level, because a peer decides how often it happens and the trace file has a daily
limit.

## Test coverage

`a_capture_that_is_killed_fails_the_share_for_both_peers` in `rust/telepathy-core/src/engine/video/call/tests/shares/mod.rs` kills the
capture process and reads the record.
