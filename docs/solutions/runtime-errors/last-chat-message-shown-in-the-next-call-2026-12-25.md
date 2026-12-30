---
title: A Contact's Last Chat Message Appeared in the Next Call
date: 2026-12-25
category: docs/solutions/runtime-errors/
module: telepathy-core Flutter callbacks
problem_type: runtime_error
component: service_object
severity: medium
symptoms:
  - "A chat message from one contact shows in the call with the next contact"
  - "The message was sent just before the first contact hung up, after one with a file"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/flutter/mod.rs
  - rust/telepathy-core/src/engine/frontend_events/mod.rs
tags: [flutter-rust-bridge, callbacks, ordering, chat, dispatcher]
---

# A Contact's Last Chat Message Appeared in the Next Call

Findings: API-03 and API-08 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

The dispatcher calls the frontend in the order events happen. Each Dart callback sat behind a
mutex that `notify` held until Dart answered. While Dart saved the files of one message, the
next message waited for the mutex in Rust. The end of the call uses another callback, so it
passed that message. Dart cleared the conversation, and the late message opened the next one.

## Solution

> **Updated 2026-12-26.** The callbacks and their mutexes are gone. One handler receives every event,
> and each message names its call
> ([details](accept-pressed-after-the-offer-ended-2026-12-26.md)).

`notify` holds the mutex only while it calls the closure, and waits for the answer after
releasing it. Every event reaches Dart in the order the dispatcher sent it.

## Prevention

- Handlers can overlap at an `await`. Change state before the first
  `await`, and check that the call is still the current one after it.
- Never hold a lock while waiting for the frontend.
- `a_message_reaches_dart_before_the_end_of_its_call` in `frontend_events.rs` covers the order
  through the real Flutter callbacks.
