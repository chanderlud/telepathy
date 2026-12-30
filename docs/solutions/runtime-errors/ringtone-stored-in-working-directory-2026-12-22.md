---
title: Custom Ringtone Stored In The Working Directory
date: 2026-12-22
category: docs/solutions/runtime-errors/
module: telepathy-core player, preferences controller
problem_type: runtime_error
component: service_object
severity: low
symptoms:
  - "Choosing a ringtone overwrites the target of a ringtone.sea link in the working directory"
  - "The custom ringtone is not sent after starting the app from another directory"
  - "Custom ringtones never work on Android and iOS"
  - "A file that failed to convert is shown as the selected ringtone"
  - "Contacts hear the default sound instead of a long custom ringtone"
root_cause: wrong_api
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/player.rs
  - rust/telepathy-core/src/engine/media/controls/mod.rs
  - lib/controllers/preferences_controller.dart
  - lib/core/files/saved_files_native.dart
tags: [ringtone, storage, working-directory, symlink, preferences, upgrade]
---

# Custom Ringtone Stored In The Working Directory

Finding: [SEC-030](../../findings/2026-12-19-security-audit/SEC-030-ringtone-conversion-follows-a-working-directory-.md).

## Problem

`load_ringtone` wrote `ringtone.sea` to a relative path, and each outgoing call
read it back. The working directory depends on how the app was started, other
users may be able to write to it, and it is read-only on Android and iOS. The
write followed links. The read sent up to 4 MiB of whatever the path named to
the contact, without checking that it was a sound.

The settings screen saved the preference before the conversion ran and ignored
its result, so a failure left the wrong file name on screen.

## Solution

- `load_ringtone` returns the converted bytes and writes nothing.
- `set_custom_ringtone` holds the bytes in the core. It accepts only a SEA file of
  at most 4 MiB that passes `check_sea_file`, and an error keeps the current
  ringtone. The check decodes the whole file the way the player does, because a file
  with a valid header can still have missing or damaged chunks. The longest one takes
  about 26 ms. The conversion runs the same check, so the app can store its result
  before switching to it.
- The app writes the bytes to the application support directory through a
  temporary file and a rename.
- `PreferencesController` owns the order of steps: convert, store, hand to the
  core, save the preference. If a step after the store fails, the previous ringtone is
  stored and handed over again.
- At startup the stored file is restored. With only the old preference, the WAV
  file is converted again. If that fails, the setting is cleared and a dialog
  says so. An old `ringtone.sea` is not imported, because its origin is unknown.

## Prevention

- Do not use relative paths for application data. Ask `path_provider` for a
  directory in Dart and pass bytes to the core.
- Save a preference after the operation it describes has succeeded.
- `converting_a_ringtone_leaves_the_working_directory_alone`,
  `offer_protocol_never_carries_a_ringtone_that_is_not_sea` and
  `test/controllers/preferences_controller_test.dart` cover these rules.
