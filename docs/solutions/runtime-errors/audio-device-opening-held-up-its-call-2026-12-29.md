---
title: A Call Could Not End While Its Audio Device Opened
date: 2026-12-29
category: docs/solutions/runtime-errors/
module: telepathy-core media
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A hang-up during 'Connecting' does nothing, and end_call returns after five seconds with the call still there"
  - "The peer stays in a call with nobody until the device has opened"
  - "A shutdown, a block or a removed contact waits for the device as well"
  - "A sample of the process shows a runtime worker inside cpal, below setup_input or setup_output"
root_cause: thread_violation
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/internal/media/device_thread.rs
  - rust/telepathy-core/src/internal/media/audio.rs
  - rust/telepathy-core/src/internal/media/call_audio.rs
  - rust/telepathy-core/src/internal/call/controller/mod.rs
  - rust/telepathy-core/src/internal/room/controller.rs
tags: [audio-devices, cpal, blocking, hang-up, timeout, device-thread, ios-audio-session, rooms, audio-test]
---

# A Call Could Not End While Its Audio Device Opened

Finding: MS-AUDIO-20 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/audio.md).

## Problem

A call into an audio driver blocks until the driver answers. A direct call, a room and an audio
test opened their devices on the async task that also hears their end. While a driver took
seconds, or hung, nothing could end the call. The peer waited in a call with nobody, `end_call`
gave up after five seconds, and a worker thread of the runtime was gone. The query for the
microphone's rate and the close of a stream ran on the same tasks.

## Solution

One thread makes these driver calls, one after the other (`DeviceThread` in
`media/device_thread.rs`). The task that asked waits for the answer without blocking.

- The direct call, the audio test and the room select on their end while a device opens. The
  direct call ends as it would just after the devices had opened, so the peer gets the goodbye and
  the slot is free at once.
- A stream that opens after its call has ended is closed on the device thread when the driver
  returns. Its channel is closed and its error callback is retired before that.
- A device gets twelve seconds. Then the call ends with "The microphone did not respond" or "The
  speaker did not respond".
- The next call waits behind a call that still hangs. Once that call has taken twelve seconds,
  later calls are refused at once with the same message.
- Streams close on the thread too. Their call waits three seconds for that.
- The iOS audio session changes on the thread, so it is activated before the streams of its call
  and deactivated after the last of them, also after one that opened late.
- A panic of the driver goes on in the task that asked.

## Pitfalls

- Use a thread of your own. The runtime waits for the tasks of `spawn_blocking` when it is
  dropped, so a driver that hangs would keep the process from exiting, and so would every test
  that leaves a device parked.
- Under a paused test clock, tokio moves the time on while the device thread works, because it
  knows nothing of that thread. A healthy open then runs into the limit. Stop the clock only once
  the driver has the call that hangs, or test a call that hangs from the start.
- Do not give the device and the setup that waits for it the same limit. An accepted call's setup
  ends after ten seconds as an unanswered offer. With ten for the device too, the two race, and
  the user reads one message or the other.
- Wait for the streams to close before the call's end is reported, or the order of events changes
  for every driver that answers. Do not wait behind an open that nobody waits for any more, or a
  hang-up waits for the driver again.
- The task that waits and the task that asked for the cancellation both hear it. A `select!`
  over "the controller is ready" and "the join was cancelled" needs `biased`, or a cancelled
  join reports a room.
- macOS holds the open of the microphone while it asks the user for it, so the microphone has no
  limit there.
- A test that parks a device to hold a call in some state no longer holds it. Park the close of a
  stream for a window of three seconds, or assert what the test is about.
- A temporary such as `unbounded_channel().0` keeps its receiver until the statement ends. A
  stream that fails while it opens then still finds a reader.

## Test coverage

- `media::device_thread::tests`: order, limit, a call nobody waits for, a driver that hangs, a
  panic, closing.
- `media::call_audio::tests`: the two messages after twelve seconds, a late microphone, the next
  call behind a driver that hangs.
- `media/opening_devices.rs` in the core integration suite: a hang-up as caller and as callee, a
  block, a removed contact, another identity, a shutdown, an audio test and two rooms.
- `shutdown_ends_a_room_whose_audio_input_is_parked` in the CLI tests.
