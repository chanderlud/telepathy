---
title: Flutter boundaries, orderings and long names that no test reached
date: 2026-12-27
category: docs/solutions/ui-bugs/
module: Flutter controllers, contacts list and settings
problem_type: ui_bug
component: frontend_stimulus
severity: medium
symptoms:
  - "Online contacts stayed in the order they were added instead of being sorted by name."
  - "At a window width of exactly 600 px the settings page had no menu and no button to open one."
  - "A long profile name pushed Set Active, Copy Peer ID and Delete out of its row."
  - "A primary color typed as six hex digits made the accent transparent."
  - "The loss chart held 101 samples and scaled to a maximum that no longer included its newest sample."
  - "Removing one of several images pasted at once removed all of them from the draft."
  - "Stored screenshare settings that were not base64 stopped the app before it had a window."
  - "A second save of the screenshare options in one visit stored the old value of every option that was not changed again."
root_cause: logic_error
resolution_type: code_fix
related_components:
  - lib/controllers/statistics_controller.dart
  - lib/controllers/chat_controller.dart
  - lib/controllers/network_settings_controller.dart
  - lib/widgets/contacts/sorted_contacts_list.dart
  - lib/widgets/contacts/contact_widget.dart
  - lib/widgets/contacts/room_widget.dart
  - lib/screens/settings/view.dart
  - lib/screens/settings/sections/profiles.dart
  - lib/screens/settings/sections/general.dart
  - lib/screens/settings/sections/overlay/overlay_position_widget.dart
  - lib/screens/settings/sections/screenshare_settings.dart
  - lib/core/utils/format_utils.dart
tags: [flutter, boundary, sorting, layout-overflow, validation, stored-data, mutation-testing]
---

# Flutter boundaries, orderings and long names that no test reached

Findings MS-FLUTTER-01 to 05, 10, 12 to 14, 22, 35, 41 to 46, 48, 52 to 54, 56, 60 to 62, 65, 66, 68, 71 and 73 of the
[mutation and stress campaign](../../findings/2026-12-27-mutation-stress-campaign/flutter.md).

## Problem

These defects sat at a boundary value, in an ordering, or behind an input that the tests never used.

| Finding | Defect | Fix |
| --- | --- | --- |
| MS-FLUTTER-01 | The loss window removed its oldest sample only once it held 101, and recomputed its maximum before adding the newest sample | The oldest sample leaves on every update, and the maximum is taken after the newest one is in |
| MS-FLUTTER-02 | The contact comparison called two statuses the same only when they were equal, and two connected sessions carry different addresses | Contacts are ranked as connected, connecting or offline and sorted by name within a rank |
| MS-FLUTTER-03 | The settings page was wide above 600 px and narrow below it | The page is narrow up to `AppConstants.wideLayoutBreakpoint`, like the home page |
| MS-FLUTTER-04 | A profile name took the width it wanted | The name is cut with an ellipsis and the buttons keep their place |
| MS-FLUTTER-05 | Any hex digits were read as an ARGB value | The field uses `TpColorPicker.parseHex`, which reads three or six digits as opaque and eight with their opacity |
| MS-FLUTTER-10 | A draft's name was its file name plus the time in milliseconds, and drafts are removed and sent by name | A number follows the time when the name is already in the draft |
| MS-FLUTTER-12 | `base64Decode` threw on a damaged stored screenshare configuration before the core could fall back to its defaults | Text that is not base64 is logged and treated as nothing stored |
| MS-FLUTTER-13 | The contact and room editors accepted a blank name, and the room editor one past 256 characters | A blank contact name keeps the previous one, and a room name is trimmed and checked like one typed into the add form |
| MS-FLUTTER-14 | A number rounded to three digits was padded with zeros to four characters, so 123 read as 1230 | The padding is gone |
| MS-FLUTTER-22 | The overlay's position box was drawn where the stored place put it, which can be outside the preview after a change of monitor | The box is drawn at the nearest edge of the preview |
| MS-FLUTTER-35 | The screenshare page kept the copy of the stored settings it read when it opened, and filled every edit from that copy | The page reads the stored settings again once the backend has taken a save |
| MS-FLUTTER-41 | `int.tryParse` read a port such as `0x50` as 80 | Ports are parsed with radix 10 |
| MS-FLUTTER-42 | The color picker compared the color of its parent with the one it shows, so a rebuild took a choice back | It takes a color only when the parent passes a new one |
| MS-FLUTTER-43 | The digits of a rate were counted before rounding, so 99,999 bytes read 100.0 KB | They are counted after rounding |
| MS-FLUTTER-44 | A `DartError` printed only its type into the log | `errorText` gives its message, and the warning names the record |
| MS-FLUTTER-45 | The title of the incoming-call prompt grew with the contact's name and pushed Accept off the screen | The title has at most three lines |
| MS-FLUTTER-46 | The resize corner covered the smallest overlay box | The corner leaves the top left half of a small box free |
| MS-FLUTTER-48 | The fallback for a damaged stored overlay caught an error type that preferences never throw | Any error means the default overlay |
| MS-FLUTTER-52 | The button that removes a file from the composer was built only under the mouse | It always shows on touch platforms, and the keyboard and a screen reader reach it on a desktop |
| MS-FLUTTER-53 | Contact names were compared by code unit, so lower case came last | Names are compared in lower case |
| MS-FLUTTER-54 | The accent field dropped the leading zeros of a color | It always shows eight digits |
| MS-FLUTTER-56 | The composer took an image only on Ctrl+V, also on a Mac | Cmd+V works on Apple platforms too |
| MS-FLUTTER-60 | The path of the custom ringtone had no width limit in its row | It wraps in the width that is left |
| MS-FLUTTER-61 | The name in a member chip pushed the remove button out of the dialog | The name is cut where the chip ends |
| MS-FLUTTER-62 | The files of a draft took all the height they needed | They take at most a third of the panel and scroll |
| MS-FLUTTER-65 | Every error while reading the overlay meant the default one, which the next save stored | Only a value of the wrong type does |
| MS-FLUTTER-66 | Every error while restoring the ringtone deleted it | Only a ringtone the backend refuses is deleted |
| MS-FLUTTER-68 | A button that is hidden but still built took clicks | A cover takes the first tap and shows the button |
| MS-FLUTTER-71 | A ringtone that is never readable was only logged | The start says that the default one is in use |
| MS-FLUTTER-73 | A stored number beyond the end of its slider was shown as the end and used as stored | It is brought within the limits when it is loaded. An overlay size that no window can have becomes the default one |

## Prevention

- Test a threshold at the value itself and on both sides of it. The settings page, the layout helpers, the room details size limit and the file name length each needed the exact value.
- Sort with a rank and a tie-break. A comparison that returns "first" for both orders of a pair leaves the list in insertion order without failing.
- Put any text the user or a peer can choose into a `Flexible` or `Expanded` child with an overflow, and test the row with a long name in several scripts.
- Read stored data as if another program wrote it. Decode inside a `try`, and fall back to what a new installation starts with.
- Give a form that edits a value the checks of the form that creates it.
- After a save, read back what was stored before the next edit starts from it. Let the fake in the test report the values it took. A fake that always reports nothing stored made the stale copy look right.
- An action that appears on hover needs a way in for touch, the keyboard and a screen reader. Test it on a touch platform and with Tab.
- When a fallback catches one error type, test it with the error the store really throws.
- A fallback for damaged data must not catch a failed read. Test it with a store that fails once and then works.
