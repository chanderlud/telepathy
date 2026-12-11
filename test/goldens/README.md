# Golden tests

These screenshot tests are the visual contract for Telepathy's screens and
design-system components. Flutter compares the decoded PNGs pixel-for-pixel.
A difference of one pixel fails the comparison.

## Running

```sh
flutter test --tags golden                   # compare against the baseline
flutter test --tags golden --update-goldens  # re-capture after an intended change
flutter test --exclude-tags golden           # everything except the goldens
```

The root `dart_test.yaml` declares the `golden` tag. The full suite
(`flutter test test`) includes it. Images are tied to the renderer in
Flutter 3.50.1, pinned in `.github/workflows/ci.yml`. Text and vector
rasterization also differ across operating systems. On macOS and Windows
the tag is skipped. Use Linux with the pinned Flutter version to compare
or re-capture images.

## What is covered

The four suites in `test/goldens/` compare 36 images in `test/goldens/goldens/`.

| File | States |
|---|---|
| `home_golden_test.dart` | `demo`, `room-active`, and `empty` mock scenarios at 1280x800 and 400x800, the narrow demo at Android density, hovered contact and room rows, keyboard focus after Tab, the "Room details copied" toast |
| `settings_golden_test.dart` | Every settings section (General, Audio & Video, Profiles, Networking, View Log, Overlay), the open input-device dropdown, a disconnected output device, the overlay color picker, the narrow window with the section menu open |
| `dialogs_golden_test.dart` | Add-entry chooser, add-contact form (empty and with an inline error), add-room form (empty and with members), edit contact, edit room, and the error, update-available, accept-call, and unsaved-changes dialogs from `lib/core/utils/dialog_utils.dart` |
| `chat_call_golden_test.dart` | An active direct call (wide and narrow), muted and deafened controls, and a chat with received and sent messages, Unicode text, file and image attachments, a pending attachment, and the focused input |

Each screen test boots the real `HomePage` inside `TelepathyShell` through
`pumpInShell` and drives it the way a user would, by tapping visible text or
icons. The data comes from the mock backend in
`lib/core/testing/mock_backend.dart` (`support/golden_app.dart` wires it like
`lib/mock_main.dart` does).

Three component suites under `test/ui/components/` compare another 17 images.
Each carries the `golden` tag, loads Nunito in `setUpAll`, and stores its
images in the suite's own `goldens/` directory.

| File under `test/ui/components/` | Images | States |
|---|---:|---|
| `core/core_goldens_test.dart` | 3 | Control gallery, hover/tooltip/keyboard focus, slider drag |
| `overlay/overlay_goldens_test.dart` | 5 | Confirmation and scrolling dialogs, danger toast, opaque and translucent color picker |
| `text/text_components_golden_test.dart` | 9 | Outlined, bare and multiline fields, selection and context menus, closed and open selects |

## Reviewing a diff

On a golden mismatch, CI uploads the failure images in the `flutter-golden-failures`
artifact. Locally, look in the git-ignored `failures/` directory beside the
failing test file. For a pixel difference between equal-sized images, Flutter
writes four files.

- `<name>_masterImage.png` is the committed baseline.
- `<name>_testImage.png` is what the current code rendered.
- `<name>_isolatedDiff.png` shows only the changed pixels. Start here to see
  where the change is.
- `<name>_maskedDiff.png` marks the changed pixels on the rendered test image.

The failure message also reports the percentage of pixels that differ.

1. Run `flutter test --tags golden` and open each `_isolatedDiff.png` and its
   `_testImage.png`. Confirm that every changed region is one the PR
   intends, such as the dialog radius or the hover tint.
2. Fix unintended differences in the source. Re-capture with
   `--update-goldens` only when you can explain every changed region.
3. Open every changed baseline and list the images in the pull request.
   GitHub's "Files changed" tab offers side-by-side, swipe and onion-skin views.

When upgrading Flutter, re-capture **every** golden on Linux with the new CI
version. Keep the baseline update in its own commit with no source changes.
Reviewers should confirm the diffs are rasterization-level only and investigate
changes to layout, content or control state separately.

## Keeping the images deterministic

- Only tests under `test/goldens/` get Nunito automatically, through
  `flutter_test_config.dart` and the bundled `FontManifest.json`. Any other
  test that measures text must load the font in `setUpAll`, for example
  `setUpAll(Harness.loadAppFont)` from
  `test/widgets/home/support/layout_harness.dart`. The default test font
  has different glyph widths and line heights.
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

For a screen, use `goldenTest` and `expectGolden` from `support/golden_app.dart`.
For a component, extend the suite for its family under `test/ui/components/`.
Find widgets by visible text, semantics, existing keys, or icon asset
(`svgAsset('Phone.svg')` in screen tests). Assert the expected state before
capturing so a broken flow reports which interaction failed.
