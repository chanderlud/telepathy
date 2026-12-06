# Golden tests

These screenshot tests are the visual contract for the move from Material to
the Telepathy design system
(docs/plans/2026-12-06-001-refactor-custom-ui-design-system-plan.md). The
committed images in `goldens/` are the BEFORE baseline, captured on the
pre-migration UI. Every PR in the migration stack either leaves them
untouched or updates them on purpose, and reviewers judge each change from the
image diff.

## Running

```sh
flutter test --tags golden                   # compare against the baseline
flutter test --tags golden --update-goldens  # re-capture after an intended change
flutter test --exclude-tags golden           # everything except the goldens
```

The `golden` tag is declared in the root `dart_test.yaml`. Plain
`flutter test` runs the goldens too. Text and vector rasterization differ
between operating systems, so the tag is skipped on non-Linux hosts. Capture
and compare on Linux, which matches the `ubuntu-latest` CI runner.

## What is covered

| File | States |
|---|---|
| `home_golden_test.dart` | `demo`, `room-active`, and `empty` mock scenarios at 1280x800 and 400x800, the narrow demo at Android density, hovered contact and room rows, keyboard focus after Tab, the "Room details copied" snackbar |
| `settings_golden_test.dart` | Every settings section (General, Audio & Video, Profiles, Networking, View Log, Overlay), the open input-device dropdown, the overlay color picker, the narrow window with the section menu open |
| `dialogs_golden_test.dart` | Add-entry chooser, add-contact form (empty and with an inline error), add-room form (empty and with members), edit contact, edit room, and the error, update-available, accept-call, and unsaved-changes dialogs from `lib/core/utils/dialog_utils.dart` |
| `chat_call_golden_test.dart` | An active direct call (wide and narrow), muted and deafened controls, and a chat with received and sent messages, Unicode text, file and image attachments, a pending attachment, and the focused input |

Each test boots the real `HomePage` inside `TelepathyShell` through
`pumpInShell` and drives it the way a user would, by tapping visible text or
icons. The data comes from the mock backend in
`lib/core/testing/mock_backend.dart` (`support/golden_app.dart` wires it like
`lib/mock_main.dart` does). Only the Rust bridge types are faked.

## Reviewing a diff

When a comparison fails, Flutter writes four images per golden to
`test/goldens/failures/` (git-ignored):

- `<name>_masterImage.png` is the committed baseline.
- `<name>_testImage.png` is what the current code rendered.
- `<name>_isolatedDiff.png` shows only the changed pixels. Start here to see
  where the change is.
- `<name>_maskedDiff.png` shows the changed pixels over the baseline.

The failure message also reports the percentage of pixels that differ. For a
PR that is meant to change pixels:

1. Run `flutter test --tags golden` and open each `_isolatedDiff.png` and its
   `_testImage.png`. Confirm that every changed region is one the PR
   intends, such as the dialog radius or the hover tint, and that nothing
   moved that should not have. Layout must stay identical (plan requirement
   R2).
2. Re-capture with `--update-goldens` and commit the PNGs in the same PR.
   GitHub shows image diffs side by side, with swipe and onion-skin views,
   in the "Files changed" tab.
3. A PR that is not meant to change pixels, such as the token PR, must
   produce no golden changes at all.

## Keeping the images deterministic

- `flutter_test_config.dart` loads every font in the test bundle's
  `FontManifest.json` before any test runs: Nunito, plus MaterialIcons while
  `uses-material-design` is on. Unloaded families would render as test-font
  boxes. Only glyphs that Nunito covers render, so fixtures use Latin,
  extended Latin, and Cyrillic text without emoji or CJK.
- SVGs come from the real `assets/icons/` files.
- `settle()` advances fake time in fixed 100 ms steps and never calls
  `pumpAndSettle`, so endless spinners (a connecting contact) land on the
  same frame every run.
- `goldenTest()` makes the text caret static and hides the debug banner.
- The call timer is a wall-clock `Stopwatch`. `GoldenApp.startCallWith`
  enters the call without starting it, so the duration reads 00:00:00. The
  `room-active` scenario starts it through the mock backend and is captured
  well within its first second.
- Log timestamps and chat times are fixed fixture values.

## Adding a golden

Use `goldenTest` and `expectGolden` from `support/golden_app.dart`. Find
widgets by visible text, semantics, existing keys, or icon asset
(`svgAsset('Phone.svg')`). Never use Material widget types such as
`IconButton`, `TextField`, or `AlertDialog`, because the migration
removes them. Assert the state you expect before capturing, so a broken flow
fails with a clear message instead of an unexplained image diff.
