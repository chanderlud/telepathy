---
title: Chat work stays with the call it started in
date: 2026-12-08
category: docs/solutions/runtime-errors/
module: Flutter chat controllers
problem_type: runtime_error
component: frontend_stimulus
severity: high
symptoms:
  - "A file picked or pasted in one call appears in the composer of the call that replaced it, ready to be sent to the wrong contact."
  - "A message that finishes sending after its call changed edits the next call's draft or conversation."
  - "An error about an earlier call's file interrupts the call on screen."
  - "The Send button comes back while a message is still in flight, and the same draft reaches the backend twice."
root_cause: async_timing
resolution_type: code_fix
related_components:
  - lib/controllers/chat/chat_controller.dart
  - lib/controllers/chat/chat_input_controller.dart
  - lib/widgets/chat/chat_widget.dart
  - lib/controllers/state_controller.dart
tags: [flutter, chat, file-picker, paste, generation, async-race, call-lifecycle, widget-test]
---

# Chat work stays with the call it started in

## Problem

Picking a file, reading it, pasting, and sending a message each wait on something outside the chat: the platform picker, a background isolate, the clipboard, the network. While they wait, the call can end, another contact can call, or the same contact can call again.

`ChatStateController` follows those calls and clears the conversation, draft and attachments of a call that is over. Work started in the earlier call then finished in whichever call was on screen. A picked or pasted file joined the next contact's composer, a late send edited the next call's draft, and a picker or read that failed raised its dialog over the new call.

Two shapes of the same mistake appeared more than once:

- The call was read after the wait instead of before it, so the work was stamped with the call that was current when it finished.
- Only the success path was checked. A read that failed after its call had ended still showed its dialog, and a send that ended after its call changed cleared the send claim that by then belonged to the next call.

## Solution

- **One identity per call.** `ChatStateController.callGeneration` changes whenever the chat moves to another call or to no call, including the same contact calling again. Work reads it when it starts and carries it along.
- **Check before anything reaches the chat, and in every catch.** `chooseFile`, `addAttachment` and both paste paths compare the generation before a file is attached or a failure is reported. A result or a failure from an earlier call ends quietly.
- **A send holds a claim that only it can release.** `beginSend()` returns a `SendClaim`, or null when a message is already in flight. `endSend` takes a claim back only from the send that holds it: the type cannot be made anywhere else, a claim that has ended a send is spent, and a call change clears the claim. A send held across a call change therefore cannot reopen Send while the next call's message is in flight. The caller keeps the claim and hands it back in `finally`.
- **A completion edits only its own call.** The widget returns before `messageSent` when the generation changed, and shows no failure dialog for a call that is over.

New work in the chat should follow the same three steps: read `callGeneration` before the first `await`, pass it to everything that runs later, and compare it before attaching, editing or reporting anything.

## Test coverage

Each race has a test that holds the slow step open, changes the call, then lets it finish.

- Picks: a chosen file joins the composer of its own call, is dropped after another contact calls or the same contact calls again, and a read that fails is reported over its own call and silently dropped after a call change. [Pick tests](../../../test/widgets/chat/composer/chat_pick_race_test.dart)
- Pastes: a paste that finishes during its own call is attached, and one begun in an earlier call is dropped. [Paste tests](../../../test/widgets/chat/composer/chat_paste_race_test.dart)
- Sends: one message in flight at a time, a late completion leaves the next call alone, a send held across a call change does not release the next call's send, and a spent claim cannot end a later send. [Send tests](../../../test/widgets/chat/composer/chat_send_race_test.dart)
- Drafts and files that outlive the call are never sent with the next one. [Draft tests](../../../test/widgets/chat/composer/chat_draft_test.dart)

Three things make these tests wrong or slow in ways that are easy to miss:

- A `Completer` made in `setUp` belongs to the real zone. In a widget test its completion waits for real time, so it fires only inside `runAsync`, after the test has moved on, and a test can pass without exercising the path it names. Make it in the test body.
- A file read in `compute` runs in an isolate that only runs under real time, and what follows the read waits for a frame of the test's fake clock. A polling loop inside `runAsync` never sees the result and runs for its whole timeout. Alternate `tester.runAsync` with `tester.pump()` until a predicate holds, and fail when it never does.
- `StateController.endOfCall()` starts a one-second pause before calls are allowed again. Pump a second before starting the next call and before the test ends.

The mobile picker path, where a chosen file has no path of its own, has no automated test because it needs Android or iOS.
