---
title: A Peer Could Queue Video Events Without Limit
date: 2026-12-28
category: docs/solutions/runtime-errors/
module: telepathy-core video sessions
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "Memory grows while a contact offers and stops shares over and over"
  - "A player is prepared for a share that has already failed"
root_cause: missing_validation
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/video/sessions/mod.rs
  - rust/telepathy-core/src/engine/video/call/
tags: [video, screenshare, limits, frontend-events, peer-input]
---

# A Peer Could Queue Video Events Without Limit

Findings: [MS-VIDEO-02 and MS-VIDEO-03](../../findings/2026-12-27-mutation-stress-campaign/video.md), and
[MS-ROOMS-22](../../findings/2026-12-27-mutation-stress-campaign/rooms.md).

## Problem

Every share a peer offers and stops causes two lifecycle events. A task hands them to the frontend one
at a time, and the queue in front of it had no limit. A peer sends offers faster than a busy frontend
takes the events. A test offered and stopped 501 shares within 0.3 seconds behind a frontend that had
stopped answering, and the core admitted the next one.

A control that cannot be read ends the session it names. That covered running sessions and local
offers. A remote offer whose player was still being prepared was missed, so the player was started
after the failure and waited for media until the session's deadline.

## Solution

`VideoSessions` counts the events that wait for the frontend and refuses remote offers from 64 on. It
never drops an event, because each session must report its end, and the user's own shares are not
limited. The offers are admitted again once the frontend has caught up.

The count is in `FrontendEvents` and covers every session. It was first kept by each `VideoSessions`. A caller
can move an accepted call to a new session for ten seconds, and every new session started from zero while
the events of the old ones still waited. A limit on what a peer can cause has to live longer than anything
the peer can replace.

`CallVideo::receive` drops the preparation of a session named by an unreadable control and answers with
a stop, as it does for a running session.

## Test coverage

- `a_peer_that_keeps_offering_shares_fills_no_queue_behind_a_stalled_frontend` in `rust/telepathy-core/src/engine/video/call/tests/remote_offers.rs`.
- `the_sessions_a_call_moves_through_share_one_limit_of_waiting_events` in `rust/telepathy-core/src/engine/video/call/tests/shares/mod.rs`, over the
  wire.
- `an_unreadable_control_ends_a_share_that_is_still_being_prepared` in `rust/telepathy-core/src/engine/video/call/tests/unreadable_controls.rs`.
