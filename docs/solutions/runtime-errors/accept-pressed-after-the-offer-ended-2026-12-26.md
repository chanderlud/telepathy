---
title: Accept Pressed Just After the Offer Ended Left the App on "Connecting"
date: 2026-12-26
category: docs/solutions/runtime-errors/
module: telepathy-core frontend events
problem_type: runtime_error
component: service_object
severity: high
symptoms:
  - "The user presses Accept as the offer ends. The app stays on Connecting with no call behind it"
  - "The next caller is declined without a prompt"
root_cause: async_timing
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/engine/frontend_events/mod.rs
  - rust/telepathy-core/src/engine/call/slot/
  - lib/main.dart
  - lib/controllers/state_controller.dart
tags: [flutter-rust-bridge, callbacks, prompts, call-id, chat]
---

# Accept Pressed Just After the Offer Ended Left the App on "Connecting"

Findings: API-01, API-02, API-03, API-05, API-08, CALL-04 and MEDIA-05 of the
[backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

The accept prompt was a callback, and its return value was the user's answer. When the offer ended,
the core stopped waiting for that value. The app could not know, so it showed a call as connecting
that did not exist. A call on screen makes the app decline the next caller.

The app later checked the offer once more after Accept, which made this rare. An offer that ended
between that check and the core's receipt of the answer still left the app waiting.

No event said which call it belonged to either. Dart numbered its own attempts and compared the
number after every `await`.

## Solution

- The core reports everything through one `EventHandler`, as a `CoreEvent`, in the order it happened.
- `CoreEvent::IncomingCall` opens a prompt and `IncomingCallClosed` closes it. The user's answer goes
  through `answer_call(prompt_id, accept)`. It is synchronous and returns `false` when the offer has
  ended, so Dart learns in the same turn whether there is a call to show.
- The prompt's id is the `CallId` of the ringing call. The call slot owns the prompt, so there is no
  second registry that could disagree with it.
- Call events and chat messages carry the call's id. `start_call` and `join_room` return it, and
  `end_call` takes it, so a late request cannot end a newer call.
- `StateController.takesEventOf` compares ids. The first event of a call can arrive before the request
  that started it returns, so the controller takes the id from that event. Ids only grow, which
  tells it apart from the last event of an earlier call.
- A chat message for a call that is over is left out of the conversation. Its files are still saved.

## Pitfalls

- Answer the prompt and change the app's state without an `await` between them. Otherwise an event of
  the call can arrive before the app shows it.
- A frontend that cannot show a prompt has to fail its handler. The core then declines at once. A
  handler that returns normally says only that the prompt is open.
- The handler's future is still what bounds unsaved chat, so `messageReceived` must not return before
  the files are saved.

## Test coverage

- `api_02_an_accept_after_the_caller_hung_up_is_refused` in `call/scripted_call/replayed_offers.rs`, and
  `an_answer_that_comes_too_late_is_refused` in `rust/telepathy-core/src/engine/call/slot/tests/prompts.rs` for every way an offer can end.
- `events of an earlier call do not reach the one being placed` and the two tests after it in
  `test/controllers/state_controller_test.dart`.
- `a message from a call that ended is saved but not shown in the next one` in
  `test/controllers/chat/chat_controller_test.dart`.
