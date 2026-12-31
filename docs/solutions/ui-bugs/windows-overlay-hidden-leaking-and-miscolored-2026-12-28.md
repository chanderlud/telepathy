---
title: The Windows Overlay Stayed Hidden, Leaked Memory and Lost Its Red
date: 2026-12-28
category: docs/solutions/ui-bugs/
module: telepathy-core overlay
problem_type: ui_bug
component: service_object
severity: high
symptoms:
  - "Enabling the overlay during a call shows nothing until the next call"
  - "The app's memory grows by about 100 KiB for every frame the overlay draws, which is one a second"
  - "The latency turns pink, purple and blue instead of staying red"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/overlay/mod.rs
  - rust/telepathy-core/src/overlay/windows.rs
  - rust/telepathy-core/src/overlay/color.rs
tags: [windows, overlay, gdiplus, memory-leak, wine]
---

# The Windows Overlay Stayed Hidden, Leaked Memory and Lost Its Red

Findings: [MS-VIDEO-04 to MS-VIDEO-06 and MS-VIDEO-12 to MS-VIDEO-14](../../findings/2026-12-27-mutation-stress-campaign/video.md).

## Problem

**Hidden.** The core calls `show` when a call starts. For a disabled overlay that only sets `visible`.
If the user enabled the overlay during the call, the settings page called `enable` and `show`, and
`show` returned early because `visible` was set already. The new window stayed hidden.

**Leak.** Each frame loaded the overlay's font into a new GDI+ font collection. GDI+ keeps a copy of a
font that is added from memory.

**Color.** `percent_to_color` extrapolated past its last color for latencies above 200 ms.

**Closed window.** `disable` kept the handle of the window it closed, and Windows can give that handle to
another window. While `enable` waits for the new window during a call, the overlay's task can move or
redraw whatever has the old handle. This was found by reading and has not been seen.

**Second window.** `enable` waits for its window to open. A `disable` in between found nothing to close, so
the window stayed, hidden, and the next `enable` opened another.

**Rate limit.** The limit of one update per 10 ms made up for the ticks it had missed, so after any pause it
let every update through.

## Solution

- `enable` shows the new window if a call has asked for the overlay.
- The font is loaded once per process. Deleting the collection after each frame is not enough. Under
  Wine the copy stays.
- Fractions above one get the last color.
- `disable` forgets the handle.
- A window that has opened is kept only if the overlay is still enabled and has no other window. A lock
  covers this step and `disable`. Looking only at `enabled` is not enough, because another `enable` can
  have set it again.
- Missed ticks are delayed, both those of the limit and those of the redraw every second. Otherwise the
  missed redraws would hold up a move.

## Checking it without Windows

`overlay.rs` and `overlay/` need only a few crates. A small crate that includes them by symbolic link
builds with `cargo xwin build --target x86_64-pc-windows-msvc` and runs under Wine and Xvfb. CI builds
the Windows app and does not run its Rust tests, so run the tests in `overlay.rs` this way after a
change to the overlay. Give each test a process of its own, as nextest does. When several threads of one
process register the window class for the first time together, Wine can answer the next
`CreateWindowExW` with "Class does not exist". The app normally opens one overlay window at a time.

## Test coverage

- `enabling_the_overlay_during_a_call_draws_it` in `overlay.rs`, on every platform.
- `the_window_of_an_overlay_enabled_during_a_call_is_visible` in `overlay.rs`, on Windows.
- `the_window_moves_with_the_overlay_and_closes_when_it_is_disabled` in `overlay.rs`, on Windows, checks
  that the handle is gone.
- `switching_the_overlay_while_its_window_opens_leaves_no_second_window` and
  `moves_that_come_at_once_after_a_pause_are_merged` in `overlay.rs`, on Windows.
- `the_color_runs_from_green_over_yellow_to_red_and_stays_red` in `overlay/color.rs`.
- The leak has no committed test. 200 frames added about 23 MiB before the fix and at most 64 KiB after.
