---
title: An Input Reader Must Not Depend on the Wake-Up That Ends Its Stream
date: 2026-12-18
category: docs/solutions/runtime-errors/
module: telepathy-audio input processor
problem_type: runtime_error
component: background_job
severity: low
symptoms:
  - "One parked input processor thread (denoise state, encoder, 128 pooled buffers) is left behind by an occasional call teardown"
  - "Thread count of a long-running app grows slowly with the number of calls"
root_cause: thread_violation
resolution_type: code_fix
related_components:
  - ring-buffer-input
  - input-stream
  - web-audio-input
tags: [condvar, lost-wakeup, ring-buffer, drop-order, audio-input, teardown]
---

# An Input Reader Must Not Depend on the Wake-Up That Ends Its Stream

Finding: [audio-1](../../findings/2026-12-18-network-race-audit/audio.md#audio-1-a-lost-wake-up-at-input-stream-drop-leaks-the-input-processor-thread).

## Problem

The input processor thread reads device samples through `RingBufferInput::read_into`
(`telepathy-audio/src/processor/ring_buffer/mod.rs`). With too few samples it checked
`is_abandoned()`, took a private mutex and parked in an unbounded `Condvar::wait`.
The producer side, `RingBufferSender` on native and `WebAudioWrapper` on the web,
notified the condvar in `Drop::drop` and only afterwards dropped the field that holds
the ring's producer, because Rust drops fields after the `Drop` body runs.

A reader woken by that notification could re-check before the producer was gone, see
a live producer, and park again. Nothing notified it afterwards, so the thread stayed
parked for the rest of the process. The reader's own check-then-wait had the same
window, since the producer never takes the reader's mutex.

## Solution

- The reader waits at most `READ_WAIT_BOUND` (50 ms) and re-checks the ring and
  `is_abandoned()` after every wake, in both the native and the `wasm_sync` builds. A
  lost notification now costs one poll.
- `RingBufferSender` keeps its producer in an `Option` and its drop takes and drops
  it before notifying. `WebAudioWrapper` does the same with the JS closure that owns
  the web producer. The common case needs no poll.

The producer's thread is the real-time audio callback, so the fix adds nothing to it:
taking the reader's mutex there would also close the window, but at the cost of a lock
on the audio thread.

## Regression tests

- `processor::ring_buffer::ring_buffer_input_reader_woken_before_abandon_still_reaches_eof`
  replays the old drop order (notify, wait for the reader to re-park, abandon without
  a notification) and requires EOF within 3 s. It failed 25 of 25 attempts before the
  fix.
- `processor::ring_buffer::tests::dropping_the_input_sender_wakes_a_parked_reader_at_end_of_stream`
  drops a real `RingBufferSender` while a reader is parked with no bound and requires
  the wake to find the producer abandoned.

## Prevention

When one side signals a condition through a flag plus a notification, change the flag
first and notify second, and make the waiter re-check with a bounded wait when the
signalling side cannot take the waiter's lock.

