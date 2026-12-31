---
title: Flutter work that finishes after its page, its call or its turn
date: 2026-12-27
category: docs/solutions/runtime-errors/
module: Flutter controllers, core event handler and settings sections
problem_type: runtime_error
component: frontend_stimulus
severity: medium
symptoms:
  - "A call that started while the call-ended sound of the previous call was loading showed that call's failure and played its sound."
  - "Dragging a volume slider during a call changed nothing until the preference write finished, and never when the write failed."
  - "Choosing a second custom ringtone while the first was still being converted failed with a missing temporary file and left the setting, the stored file and the backend disagreeing."
  - "Closing the add dialog, the screenshare section or the overlay section while the system was still answering threw from a disposed State or controller."
  - "A second IncomingCallClosed for a prompt that was still waiting for its ringtone threw 'Future already completed'."
root_cause: async_timing
resolution_type: code_fix
related_components:
  - lib/app/core_event_handler.dart
  - lib/controllers/audio/audio_settings_controller.dart
  - lib/controllers/audio/audio_devices_controller.dart
  - lib/controllers/preferences_controller.dart
  - lib/controllers/interface_controller.dart
  - lib/controllers/network_settings_controller.dart
  - lib/controllers/turn_queue.dart
  - lib/widgets/call/call_controls.dart
  - lib/widgets/contacts/add_entry/
  - lib/screens/settings/sections/screenshare_settings.dart
  - lib/screens/settings/sections/overlay/overlay_settings.dart
  - lib/screens/settings/sections/profiles.dart
tags: [flutter, async-race, dispose, mounted, preferences, ringtone, call-lifecycle, mutation-testing]
---

# Flutter work that finishes after its page, its call or its turn

Findings MS-FLUTTER-06 to 09, 11, 18 to 21, 30, 40, 47, 49 to 51, 55, 57 to 59, 63, 64, 67, 69, 70 and 72 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/flutter.md).

## Problem

Each of these waited on something outside the widget tree and then acted as if nothing had changed meanwhile.

| Finding | What was awaited | What had changed by then |
| --- | --- | --- |
| MS-FLUTTER-06 | The call-ended sound asset | Another call was on screen and got the earlier call's failure dialog and sound |
| MS-FLUTTER-07 | The ringtone of an incoming call | The backend reported the end of the offer a second time |
| MS-FLUTTER-08 | `listDevices` | The `AudioDevices` controller was disposed |
| MS-FLUTTER-09 | The system clipboard | The add dialog was closed |
| MS-FLUTTER-11 | A preference write | The slider had moved on, or the write failed |
| MS-FLUTTER-18 | The conversion and storage of a ringtone | A second selection or a removal had started |
| MS-FLUTTER-19 | The backend's check of a screenshare configuration | The settings page was closed |
| MS-FLUTTER-20 | The save of a new profile | The create dialog was closed, and the failure went nowhere |
| MS-FLUTTER-21 | The system switching the overlay | The overlay section was closed |
| MS-FLUTTER-30 | A preference write, or the backend taking network settings | A later write or save of the same setting was already out |
| MS-FLUTTER-40 | The microphone prompt, or the backend's answer to End Test | A call was accepted, and its status was overwritten |
| MS-FLUTTER-47 | Nothing, but the dialog that used the page's text controller could outlive the page | The controller could not be disposed |
| MS-FLUTTER-49 | The file of a noise suppression model | Another model was chosen |
| MS-FLUTTER-50 | The call-ended sound after hanging up | Another call was on screen |
| MS-FLUTTER-51 | The answer to the unsaved changes prompt | The settings page was gone |
| MS-FLUTTER-55 | A codec, overlay or screenshare save | The page that asked for it does not wait, so a failure was an uncaught error |
| MS-FLUTTER-57 | Removing a damaged ringtone at startup | Nothing, but a failure kept the app from opening |
| MS-FLUTTER-58 | The backend taking network settings | The page was closed and opened again, and showed the values from before |
| MS-FLUTTER-59 | The check of the screenshare options | Another option was changed, and the end of the check dropped it |
| MS-FLUTTER-63 | The check of the screenshare options | The page was closed and opened again, and showed the options from before |
| MS-FLUTTER-64 | The turn of a setting to be written | The window closed, and the process ended with the write |
| MS-FLUTTER-67 | The backend parsing a noise suppression model | Another model was chosen and taken over first |
| MS-FLUTTER-69 | Nothing, because the place of the overlay was written when its section closed | The app was closed with the section open |
| MS-FLUTTER-70 | The turn of a setting to be written, on a phone | The system ended the app, which gives no notice there |
| MS-FLUTTER-72 | A noise suppression model being loaded | Nothing waited for it, so a failure left the page with a model that was not in use |

## Solution

- **Act before the wait when the action does not depend on it.** The reason a call ended is shown as soon as the call has ended, and a slider value goes to the backend before it is saved. `AudioSettingsController` notifies as soon as a value changes and logs a write that fails.
- **Look again after every wait.** The connected and call-ended sounds are checked against the screen once their asset has loaded and again once playback has started, and a sound that is stale by then is cancelled. `_incomingCallClosed` completes a completer only once. `AudioDevices` returns after `listDevices` when it was disposed. The dialogs and settings sections check `mounted` before they touch a controller or call `setState`, and still store what the backend already took.
- **Give operations on one resource a turn.** `TurnQueue` in `lib/controllers/turn_queue.dart` runs operations in the order they were added. The custom ringtone, the audio settings, the preference switches, the accent, the codec and overlay settings and the saves of the network settings each use one. A store promises no order for two writes that are out at once, and a guard in a widget's State lasts only as long as its page.
- **Keep an urgent operation out of the queue of slow ones.** A block of a peer waited behind saves of contacts and rooms (MS-FLUTTER-74). What the backend admits now changes in a queue of its own.
- **Report a failed save where the user still is.** A profile that could not be created shows a toast on the profiles page, because its dialog has closed by then.
- **Let one place report the end of an operation.** A sound test reports its own end. End Test only asks the backend to stop it.
- **Fix the race in every copy.** The three hang-up buttons each repeated the code of the call-ended sound. They now share `endCallOnScreen`.
- **Drain the queues before the process ends.** Each settings controller has a `settled` that completes once its changes are written. The first close of the window waits for them, with a limit.
- **On a phone, hand the queue over when the app leaves the front.** `TurnQueue.startWaiting` starts the waiting writes at once and in their order, and each runs once. This is safe only for a single write to a store that carries writes out in the order it gets them, which is what `mayStartEarly` states. The stores on Android and iOS do. The secure storage of a browser and the files on a desktop do not. MS-FLUTTER-70 says how that was checked, and an update of the storage plugins has to be checked again. An operation with several writes has to be split, because the later ones go out only after a reply.
- **Number the choices when only the last one counts.** `AudioSettingsController` drops a noise suppression model that has loaded after a newer choice. A failed choice goes back only while it is the latest, and only once the earlier changes have reached the backend.

## Tests

Each reproduction holds the awaited step open with a `Completer`, makes the change, and then releases the step. They are in `core_event_handler_test.dart`, `turn_queue_test.dart`, `audio_devices_controller_test.dart`, `add_entry_dialog_test.dart`, `call_controls_test.dart`, `preferences_controller_test.dart`, `screenshare_settings_test.dart`, `profiles_test.dart` and `overlay_settings_test.dart`.

## Prevention

- After every `await` in a State, check `mounted` before `setState`, a `TextEditingController` or `context`.
- After every `await` in a handler of backend events, compare the call that was on screen before with the one that is now.
- A controller method that reads and replaces a file, a setting and backend state in several steps needs one queue for all of its callers. A flag in a widget's State guards only that State.
- Give the backend a live value first and save it afterwards. A failed save then costs the setting at the next start and nothing during the call.
- To show that two operations take turns, assert on something the second one does with no wait before it. A removal that has not cleared its setting while the first operation is out proves the turn. A timeout proves only that the second one was slow.
- Test a setting with a store that finishes writes in the order the test picks. `test/support/preferences/parked_preferences.dart` holds each write until the test lets it through. Finish them in the order a real store would. Two rounds of code went into guarding a phone against an order that its store cannot produce.
