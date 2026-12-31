---
title: Stopping a Screen Share Held Up Chat and Hang-Ups
date: 2026-12-26
category: docs/solutions/runtime-errors/
module: telepathy-core video sessions
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "Chat and hang-ups wait after a screen share is stopped, until its FFmpeg process has exited"
  - "A stop that comes from the other person has the same effect"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/video/sessions/offers.rs
  - rust/telepathy-core/src/engine/video/call/
tags: [video, screenshare, call-controller, ffmpeg]
---

# Stopping a Screen Share Held Up Chat and Hang-Ups

Finding: MEDIA-01 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

The call's controller handles video commands, chat and hang-ups in one loop. A stop waited in that
loop for the share's worker to finish, which takes as long as its process takes to exit. The audit
showed this with a held worker. It did not time a real FFmpeg.

## Solution

`VideoSessions::begin_stop` cancels the session and returns at once. A task of its own waits for the
worker and then answers the user's request. The peer is told right away.

## Pitfalls

- The old wait also kept the peer's next offer in the queue until the last player had exited. Without
  it, a share that is stopped and started again would be refused. An offer now waits for
  `receiver_vacated` while it is being prepared, within its own deadline.
- A stopping session keeps its place. `admit` still refuses a second player for one source.

## Test coverage

- `media_01_a_stopping_share_holds_up_neither_chat_nor_a_hang_up` in `rust/telepathy-core/src/engine/call/controller/tests/teardown.rs`.
- `an_offer_that_follows_a_stop_waits_for_the_stopping_player` in `rust/telepathy-core/src/engine/video/sessions/tests.rs`.
