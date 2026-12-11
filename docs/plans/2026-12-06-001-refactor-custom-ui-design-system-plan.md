---
title: "refactor: Replace Material with a Telepathy design system"
type: refactor
status: implemented
date: 2026-12-06
stacked-on: "#120 (codex/update-dependencies, Flutter 3.50.1)"
---

# refactor: Replace Material with a Telepathy design system

## Summary

Move the Flutter UI off `package:flutter/material.dart` onto a small in-house design system built on `package:flutter/widgets.dart`. The app keeps its current layout, dark four-surface palette, user-chosen accent, Nunito type, and 10 px corners. What goes away is the stock Material behavior layered on top of that look: ink ripples, raised pill buttons, 28 px dialogs, light snackbars, the default slider and switch, Material scrollbars, and the Material text-selection chrome. When the stack lands, no file in `lib/` or `test/` imports Material or Cupertino, the 59 `// ignore: deprecated_member_use` comments from #120 are gone, `uses-material-design` is off, and `flutter_colorpicker` is replaced.

The work ships as eight stacked PRs. Each one keeps `flutter analyze --fatal-infos --fatal-warnings` and the test suite green, and each visual change shows up as a reviewed golden-image diff.

---

## Implementation Notes

The plan shipped in one PR (#121). Its history follows the stack: each phase was built on its own branch, often by a parallel subagent, and merged with a merge commit. The final tree has no Material or Cupertino import in `lib/` or `test/`. The shell runs on `WidgetsApp`, `uses-material-design` and `flutter_colorpicker` are gone, and `test/architecture/design_system_test.dart` keeps it that way.

Material removal is source-level. The locked `window_manager` 0.5.2 and the SDK's `flutter_driver` import `package:flutter/material.dart` internally, and so do five resolved transitive packages: `nested` 1.0.0 (through `provider`), `super_native_extensions` 0.9.1, `pixel_snap` 0.1.5, `url_launcher_web` 2.4.3 and the test-only `leak_tracker_flutter_testing` 3.0.10. The driver and mock entry points load the driver extension.

What changed from the plan, and why:

- **Layout parity was measured, not assumed.** Each component was sized against the Material widget it replaced on Linux, Windows, Android, and iOS. The parity tests were then deleted along with Material. Material is less uniform than the plan assumed:
  - `IconButton` uses standard density everywhere, while buttons, switches, and fields follow the platform density (compact on desktop, 48 px touch targets on mobile).
  - Comfortable density changes only vertical padding.
  - `TpDensity` reproduces these rules.
- **Visible sizes stayed close to today's.** The switch keeps its visible size (44 × 26 track, 20 px knob, 60 px wide box) instead of the 34 × 20 track in the proposal's token table below. The slider thumb is a solid 18 px accent circle with no ring. The call-control sliders use a 36 px layout height so the panel fits without scrolling.
- **Slider keyboard steps:** arrows move one division or 5%, Page Up and Page Down move 20%, and Home and End jump to the ends. The value bubble is a solid accent chip, so it stays readable over the row label it can overlap.
- **Call-control slider labels stay at 15 px.** Unifying them to 16 px pushed each slider row down by a couple of pixels in the real renderer, and layout parity took priority. The slider tracks sit at exactly the old pixel rows.
- **Buttons and fields stay readable on dark surfaces.**
  - Disabled buttons use a neutral raised fill with a muted label, not 40% opacity.
  - Ghost button labels and focused field labels use `accentText` (the accent lightened 30%), because the raw accent was hard to read on the dark panels.
  - A press changes the button tint at full size. The proposed 0.98 press scale was dropped.
- **Dialogs size like Material dialogs:** content width in 56 px steps between 280 and 560 px.
- **Hover and focus feedback.** The framework gates its highlight callbacks on highlight mode. `TpPressable` tracks hover with a `MouseRegion` and shows its ring when focused in `FocusHighlightMode.traditional`, including with a mouse connected.
- **Continuous controls.** The slider and the color picker's saturation/value area, hue strip and alpha strip build on `GestureDetector` and `FocusableActionDetector` directly and supply their own semantics. `TpPressable` supplies discrete button activation. The picker flags invalid hex input and has a compact portrait layout.
- **Toast placement.** The proposal called for an `OverlayPortal`. `TpToastHost` draws the current toast in a `Stack` above the shell's navigator.
- **The allowlist that could only shrink was dropped.** Partitions migrated in parallel, so the architecture test arrived with an empty allowlist at the end.

Bugs fixed along the way, each with a regression test:

- The attachment right-click menu threw "No Material widget found". It is now a `TpContextMenu` that opens on press.
- The switch thumb read Material's fallback theme and was drawn black.
- Long chat messages overflowed their bubble.
- The general settings hex error appeared only on a later rebuild.
- In the add-room dialog, the member picker could re-add the contact just added.
- Copying an in-memory attachment cleared the clipboard. Copy is now disabled for those attachments.
- Issues found by the real-renderer pass:
  - The mock app crashed in Settings because it lacked a `NetworkSettingsController`.
    Mock startup now calls `await initRust()` to load the bundled library for the Rust-backed Settings configuration.
  - The Add Room dialog overflowed on 420 px windows. Dialogs now use 16 px side insets below 480 px, and the form fits down to 360 px.
  - The Edit Contact and Edit Room dialogs ignored Esc and outside clicks, and cancelling a delete also closed them.
  - In the narrow layout, chat stayed disabled when the chat tab was opened after a call started.
  - A disconnected audio device left its dropdown blank. Settings saves the last known device name and displays the missing selection as a disabled row (`Unknown device` if the name is unavailable). Commit `a12a453` added a screen golden for this case.

Verification: a real-renderer pass captured 150 shots of the mock app before and after the migration (Linux, Xvfb, wide and narrow windows, all three mock scenarios) and reviewed every pair. It also exercised hover, tooltips, Tab focus, dropdown keyboard selection, typing, the right-click text menu, dialog Esc, slider drag, and scrolling on the live app.

The 36 screen goldens are accompanied by 17 component images in `test/ui/components/` (3 core, 5 overlay, 9 text).

### Token adoption at `a12a453`

The screen and feature-widget palette uses theme colors. Across `lib/screens/` and `lib/widgets/` there are 71 reads of named `colors` members and two literal black `Title.color` values in the Home and Settings page metadata. Adoption of other token groups is partial.

| Design value | Calls with a numeric literal | Named token reads |
|---|---|---|
| Typography | 24 `TextStyle` calls with a literal `fontSize` | 17 `type` reads |
| Radius | 12 `BorderRadius.circular` calls | 9 `radii` reads |
| Spacing and size | 95 `SizedBox` and 37 `EdgeInsets` calls | 1 `space` read |

Counts cover Dart source in those two directories. Each constructor counts once if it takes a direct numeric font size, radius, dimension or inset, including named constructors. Token counts include local aliases of `context.tp`. The chooser card reads `motion.fast`, while the home layout still sets its 250 ms animation duration directly. Further conversion of inline styles and dimensions is deferred to preserve the measured layout, including the 15 px call-control labels.

### Review follow-ups

A final review of the migration found regressions against the Material widgets and
older bugs in the rewritten code. They were fixed on top of the migration, test-first
except for the mobile picker path listed under Still to do:

- Dialogs pad by the on-screen keyboard inset and toasts rise above it.
- A pointer context menu is a transparent modal route again: a click outside closes it without reaching the control underneath, and system Back closes only the menu. Menu type-ahead also matches word starts, after label starts.
- A slider commits a tap on release instead of on press, so a press that becomes a scroll changes nothing. The switch thumb follows drags, a click that drifts a little still toggles, a trackpad pan scrolls the page, and a switch or slider disabled mid-drag returns to rest.
- Selectable text no longer adds a Tab stop per row. Like Material's `SelectableText`, it cannot be reached from the keyboard (see Still to do). It offers a named Copy action, which iOS and Android list, and an activate action, which every platform delivers; both copy the whole text. A long press selects the row and opens the Copy toolbar on Android accessibility services and Linux AT-SPI. Text selections show a magnifier on Android and iOS, sized to the line.
- Settings regains the iOS edge-swipe back gesture, except on the Networking section, where the unsaved-changes guard disables it.
- The chat follows calls from construction, so a draft, its attachments and the conversation end with their call even while the chat tab is not built. A picked or pasted file, and a message whose send completes late, stay with the call and draft they started in. One message is in flight at a time, so a second Send cannot hand the backend the same draft, and a send held across a call change does not reopen Send for the next call while its message is in flight. A file picker that fails after its call ended, or whose file cannot be read, reports nothing over the next call.
- The Add New cards and the Contacts heading keep their height with enlarged text.
- The Windows overlay preview stays off a live call's overlay even when the call starts while Settings is open, and reverting the primary color clears a stale error.
- A finished or failed profile deletion closes only its own confirmation. A contact whose call is accepted over an open editor can be neither deleted nor renamed.
- System Back asks before discarding unsaved network settings, and a Settings page with nothing below it keeps the platform back behavior.
- Copying a saved attachment places a `file://` URI on the clipboard.
- Mock mode provides every provider the real app does, overlay included; a parity test keeps the two lists equal.
- A missing theme is reported in debug builds instead of silently falling back to the default palette.
- The architecture test also rejects SDK implementation imports, conditional imports, analyzer suppressions and app imports inside `lib/ui`.
- The smoke jobs fail on a logged start-up error, where a negated `grep` under `set -e` never did. That showed the iOS app panicking over its trace file, which no longer fails start-up. The macOS smoke job stays red: CI builds the app without a certificate and the keychain refuses it. [What the smoke jobs could not see](../solutions/runtime-errors/startup-failures-the-smoke-jobs-could-not-see.md)

### Still to do

- Check text selection handles, the toolbar and the magnifier hands-on on Android and iOS.
- Exercise browser-only Settings behavior in an automated browser run. The audio and networking widget tests have web-only cases, which the Linux VM suite skips. The original verification also left the web build pending.
- Keyboard-only users cannot select or copy chat messages or log lines. As with Material's `SelectableText` before the migration, Tab skips the rows. A selection area around each list would give them one Tab stop where select-all and copy work.
- Check large-font layouts beyond the add-entry chooser cards and the Contacts heading. Large-font support across screens is incomplete.
- The macOS smoke job fails because CI's macOS build is unsigned and the keychain refuses it, and the app stops before its first window when secure storage is unavailable on any platform. Sign that build with a development certificate, or have the app start and report the failure instead.
- The mobile picker path, where a chosen file has no path of its own, has no automated test. It runs only on Android and iOS, so its check that the call is still the one the file was picked in was reviewed by reading.

---

The following sections record the original migration proposal, with the token table updated to the names that shipped. The implementation notes above and `lib/ui/theme/` describe the shipped design.

## Problem Frame

Flutter 3.47 froze Material and Cupertino in the SDK and published them as `material_ui` and `cupertino_ui`. Flutter 3.50 marks both SDK libraries deprecated with a library-level `@Deprecated` (`flutter/lib/material.dart:17`), so every import raises an info, and CI treats infos as fatal. #120 kept the build green by suppressing the info at each import. The SDK copy is scheduled for deletion in 2027 ([flutter#172942](https://github.com/flutter/flutter/issues/172942)).

Moving to `material_ui` would clear the deprecation, but the app would still be built from Material components and `ThemeData`. That would not fix the second problem. Telepathy already has its own visual language: a dark palette, one accent, Nunito, rounded panels, and an SVG icon set. Material controls sit inside that shell, and each call site patches them individually by clearing `hoverColor`, setting `NoSplash`, or overriding a dialog radius. The result is inconsistent. Dialogs use three corner radii, three paddings, and two button styles. Text fields come in three styles, there are five reds and three greens, and hover feedback differs across rows, menus, and buttons.

Two bugs in the current setup come directly from relying on Material:

- `CustomPositionedDialog` (the attachment right-click menu, `lib/widgets/common/custom_dialog.dart:41`) and the image preview (`lib/widgets/chat/chat_widget.dart:221`) place `InkWell` inside a `showDialog` route with no `Material` ancestor. A widget-test probe on this branch confirmed the attachment menu throws `No Material widget found.` in debug builds.
- `AppTheme.dark` resolves the switch thumb color through `Theme.of(context)` from a context above `MaterialApp` (`lib/core/theme/app_theme.dart:54`). It therefore always reads Material's fallback theme instead of Telepathy's.

---

## Requirements

- R1. No file under `lib/` or `test/` imports `package:flutter/material.dart`, `package:flutter/cupertino.dart`, `package:material_ui`, or `package:cupertino_ui`, and no `deprecated_member_use` suppressions remain.
- R2. Layout stays intact. Screen structure, panel sizes, gutters, and the compact call-details height budget (`AppConstants`, `call_details_widget.dart`) do not change. The existing layout tests in `test/widgets/home/` keep passing without tolerance changes.
- R3. Styling stays recognizably the same. Palette values, the user-selectable primary and secondary colors, Nunito, and the SVG icons carry over. Every intended pixel change appears in a golden diff that is reviewed in the PR that introduces it.
- R4. Centralize the app palette in `TelepathyTheme`, apart from data colors such as the user's overlay colors. Use theme tokens for new text styles, radii, spacing, durations and focus treatments. The implementation notes record the remaining inline values.
- R5. Interaction parity or better. Every interactive component supports mouse hover and click cursors, keyboard focus with a visible focus ring, Enter and Space activation, and an accessible role and label. Keyboard navigation, Esc-to-close, Android back, and screen-reader semantics must not regress.
- R6. Text editing works on every shipped target. Desktop gets selection, a context menu, and standard shortcuts. Android and iOS get selection handles and a toolbar. Web gets the browser-appropriate behavior.
- R7. `flutter_colorpicker` is replaced by an in-house picker, and `uses-material-design: true` is removed from `pubspec.yaml`.
- R8. Enforcement. A test fails when a Material or Cupertino import, or a `deprecated_member_use` suppression, appears in a file that is not on the shrinking allowlist. The allowlist is empty when the stack lands.

---

## Scope Boundaries

- No layout redesign, navigation restructure, new screens, or new features.
- No light theme. The token API leaves room for one, but only the dark theme ships.
- No third-party design-system package. Research found that forui, shadcn_ui, fluent_ui, and yaru depend on `material_ui` internally. shadcn_flutter is Material-free but 0.0.x and imposes its own look. naked_ui is Material-free but has low adoption. The SDK primitives already cover what the app needs.
- No `window_manager` upgrade. It imports Material internally but only exposes API calls to us. Upgrading it is a separate change, as #120 already notes.
- `flutter_driver` imports Material in `lib/driver_main.dart` and `lib/mock_main.dart` builds only. That is acceptable because those builds are test entry points.

---

## Key Decisions

**Skip the interim `material_ui` switch.** Flutter's `dart fix --apply --code=migrate_design_widgets` would replace the 59 suppressions with `material_ui` imports, but it adds a dependency only to delete it later. It also splits the app across two copies of `Theme` and `Material` while `flutter_colorpicker` still uses the SDK copy, the runtime ancestor-lookup risk #120 already called out. The existing suppressions keep CI green, and each removed suppression marks a migrated file. Fall back to `material_ui` only if the SDK deletes Material before this stack lands.

**Build on the widgets layer.** Flutter 3.50 provides `WidgetsApp`, `PageRouteBuilder`, `RawDialogRoute` and `showGeneralDialog`, `RawMenuAnchor`, `OverlayPortal`, `RawTooltip`, `RawScrollbar`, `EditableText`, `SelectableRegion`, `SystemContextMenu`, `FocusableActionDetector`, and `WidgetStatesController`. Slider, switch, tabs, progress, and toast have no raw primitive, so we build them from gestures, `CustomPaint`, `Actions`, and `Semantics`.

**Leaves first, shell last.** `TextField`, `InkWell`, `IconButton`, and `Slider` assert a `Material` ancestor, and `TextField` and the dialogs also look up `MaterialLocalizations`. `MaterialApp` therefore has to stay until the last Material widget is gone. `TelepathyTheme` is installed through `MaterialApp.builder` alongside `ThemeData`, so both themes coexist while the components move over.

**Content before containers.** A Material dialog (`AlertDialog`, `SimpleDialog`, `Dialog`) provides the `Material` ancestor for the widgets inside it. The buttons, fields, and sliders inside a dialog must therefore migrate before the dialog is replaced with `TpDialog`.

**Reimplement wrappers, then rename call sites.** `Button` (25 call sites), `TextInput` (14), `DropDown` (8), and `CustomSwitch` (9) already hide Material behind app-owned APIs. Each component PR introduces the `Tp` component, moves that wrapper's call sites to it, and deletes the wrapper. No shim stays behind.

**Use the `Tp` prefix and a `lib/ui/` home.** Prefixed names cannot collide with framework widgets (`Switch`, `Slider`, `Overlay`), and `lib/ui/` keeps the design system separate from feature widgets.

**Choose a flat, cohesive look.** These are the visible changes. They are intentionally small, and goldens show each one:

| Today (Material) | After |
|---|---|
| Ink ripple and splash, drawn square over rounded rows | Hover tint (white at 5%) and press tint (white at 9%), fading over 100 ms and clipped to the component radius |
| Pill-shaped `ElevatedButton` with a shadow; pressing swaps the fill to `secondary` | Flat button with a 10 px radius; hover moves to `accentHover`; press scales to 0.98 |
| Icon-button hover circle | Rounded-square hover tint |
| Dialogs with 10 or 28 px corners, 20, 24, or 25 px padding, an M3 surface tint, and mixed `TextButton`/`Button` actions | One `TpDialog`: `bgPanel` background, 1 px subtle border, 10 px radius, 24 px padding, ghost and primary `TpButton`s, 150 ms fade and scale |
| Light-surface `SnackBar` | Dark `TpToast`: `bgRaised`, 10 px radius, bottom center |
| Material slider thumb and value bubble | 4 px track and a 14 px white thumb that grows to 16 px on hover or drag; tooltip-style value bubble |
| Material switch scaled to 0.85 | Painted 34 × 20 track with a 16 px knob and a 150 ms slide |
| `TabBar` underline indicator | 3 px accent bar that slides over 200 ms |
| Material scrollbar and Android stretch overscroll | 6 px `RawScrollbar` thumb with no track and no overscroll indicator |
| Platform `MaterialPageRoute` transition | Fade plus a 12 px slide over 200 ms with `easeOutCubic` |
| Focus overlays only on Material widgets | One focus ring on every interactive component, shown only during keyboard navigation |

---

## Current State

The data comes from subagent audits on this branch. One audit swapped every Material import to `widgets.dart` in a scratch copy and recorded each analyzer error, so the counts reflect real symbol references.

- **59 suppressed imports:** 44 in `lib/` and 15 in `test/`. Of the `lib/` files, 8 reference no Material symbols and need only an import swap: `main.dart`, `mock_main.dart`, `controllers/chat_controller.dart`, `controllers/chat_input_controller.dart`, `core/constants/app_constants.dart`, `models/overlay_config.dart`, `widgets/contacts/call_start_lifecycle.dart`, and `widgets/contacts/sorted_contacts_list.dart`. The other 36 files hold 263 Material references.
- **Theme:** 53 `Theme` references across 22 files read only `tertiaryContainer`, `secondaryContainer`, `secondary`, `error`, `primary`, `surface`, `surfaceDim`, and `outline`, plus the `titleLarge`, `labelLarge`, and `bodySmall` text styles. There are also 45 `Colors.*` references across 19 files.
- **Components:**

  | Component | Count |
  |---|---|
  | `IconButton` | 27, 7 with tooltips |
  | `showDialog` | 13 |
  | `InkWell` | 11 |
  | `Slider` | 8 |
  | `AlertDialog` | 6 |
  | `TextButton` | 6 |
  | `SimpleDialog` | 5 |
  | `TextField` | 4, 3 of them outside `TextInput` |
  | `CircleAvatar` | 3 |
  | `SnackBar` | 3 |
  | `DialogRoute` | 2 |
  | `SelectableText` | 2 |
  | `CircularProgressIndicator` | 2 |
  | `Divider` | 2 |
  | `Scaffold` | 2 |
  | `TabBar`/`TabBarView` | 1 |
  | `DropdownMenu` | 1, behind `DropDown` |
  | `Switch` | 1, behind `CustomSwitch` |
  | `MaterialPageRoute` | 1 |
  | `MaterialApp` | 1 |
  | `Icons.*` | 7 uses of 6 glyphs |

- **Icons:** `assets/icons/` already holds 28 SVGs. Material `Icons` supply six more glyphs: call, chat, close, check-circle, error, and warning.
- **Third-party dependencies:** only `flutter_colorpicker` needs Material at runtime. Its default label selector builds a `DropdownButton` (`palette.dart:921`), which asserts a `Material` ancestor and `MaterialLocalizations`.
- **Test baseline (Flutter 3.50.1):** `flutter test` reports 167 passing and 2 skipped (both web-only), and `flutter analyze --fatal-infos` reports no issues. Eleven test files pump `MaterialApp`, and about 40 lookups find widgets by Material type. Several of those lookups are fragile or would stop testing anything after the migration:
  - About 17 `IconButton` taps in `contacts_call_target_test.dart` choose buttons by position.
  - `profiles_test.dart` uses `find.byTooltip`, which matches only Material's `Tooltip`.
  - `call_controls_test.dart:144`, `:234`, `:331`, and `:355` assert `find.byType(AlertDialog)` is `findsNothing`. Those assertions would pass vacuously once the type disappears.
  - The repository has no golden tests.

---

## Design System

### Tokens

`lib/ui/theme/` holds immutable `const` value types. `TelepathyTheme` extends `InheritedTheme` so that `InheritedTheme.capture` (`dialog_utils.dart:99`) keeps working. `TpThemeData.lerp` supports an `AnimatedTelepathyTheme`, which preserves the 200 ms accent transition that `MaterialApp`'s `AnimatedTheme` provides today.

```dart
class TelepathyTheme extends InheritedTheme {
  const TelepathyTheme({super.key, required this.data, required super.child});
  final TpThemeData data;
  static TpThemeData of(BuildContext context);
}

@immutable
class TpThemeData {
  factory TpThemeData.dark({Color accent, Color? accentHover});
  TpColors get colors;
  TpTypography get type;
  TpRadii get radii;
  TpSpacing get space;
  TpMotion get motion;
  TpFocusStyle get focus;
  static TpThemeData lerp(TpThemeData a, TpThemeData b, double t);
}
```

| Group | Tokens, mapped from today's values |
|---|---|
| Accent | `accent` (the user's primary, default `0xFF5538E5`), `accentHover` (the accent darkened 10%), `onAccent` white, `accentText` (accent lightened 30%), `selection` (accent at 40%), `selectionOnAccent` (white at 35%), `focusRing` (accent lightened 35%) |
| Surfaces | `bgApp` `0xFF222425`, `bgPanel` `0xFF191919`, `bgRaised` `0xFF27292A`, `bgOverlay` `0xFF323437` (menus and dropdowns), `bgSunken` `0xFF121212`, `scrim` (black at 54%) |
| Text | `textPrimary` white, `textMuted` `0xFFBDBDBD`, `textHint` `0xFFA9A9AA`, `textDisabled` `0xFF757575` |
| Lines | `outline` white, `borderStrong` `0xFFBDBDBD`, `borderMuted` `0xFF757575`, `borderSubtle` (white at 12%), `track` `0xFF80848E` |
| Status | `danger` `0xFFDC2626`, `dangerText` `0xFFCF6679`, `success` `0xFF22C55E`, `warning` `0xFFFFC107`, `warningText` `0xFFFF8F00`, `offline` `0xFF6B7280` |
| Meter | `meterLow`, `meterMid`, `meterHigh` (today's green, yellow, red) |
| State | `hoverOverlay` (white at 5%), `pressedOverlay` (white at 9%), `menuHighlight` (white at 10%), `menuSelected` (the accent). Disabled buttons use a neutral raised fill and a muted label; disabled switches and sliders paint at 40% opacity |
| Type (Nunito) | `heading` 20/700, `title` 20/400, `label` 18/400, `subheading` 16/600, `large` and `input` 16/400, `base` and `body` 14/400, `strong` 14/600, `caption` 13/400, `hint` 13/600, `small` 12/400, `micro` 10/400 |
| Radii | `xs` 2, `sm` 5, `md` 8, `lg` 10 (default), `chip` 14, `pill` 999 |
| Spacing | 2, 4, 6, 8, 10, 12, 16, 20, 24; `gutter` = 20 |
| Motion | `fast` 100 ms, `base` 150 ms, `medium` 200 ms, `slow` 250 ms. Curves `standard` (`easeInOut`) and `enter` (`easeOutCubic`). `motion.scaled` returns zero when passed `disableAnimations: true`. |
| Focus | 2 px ring in `accent` lightened 35%, offset 2 px, with radius equal to the component's radius plus 2. It shows only when `FocusManager.highlightMode` is `traditional`. |

The duplicate status colors collapse as follows:

- The five reds (`0xFFDC2626`, `Colors.red`, `red[700]`, and the Material error colors) become `danger` and `dangerText`.
- The three greens become `success`.
- The chip radii of 12, 14, and 16 become `chip`.
- The proposed common slider label was `large` (16 px). The shipped call-control labels keep their measured 15 px size.

Spacing inside the height-capped call-details stack is not rounded to the scale, because that layout depends on its exact pixel sum.

`web/index.html` repeats `#222425` and `#5538e5` for the loading screen, and `test/web/loading_screen_test.dart` checks for both values. Any palette change must update both files.

### Components

Every interactive component is built on `TpPressable`, which combines `FocusableActionDetector`, a `WidgetStatesController`, a click cursor when enabled and a basic cursor when disabled, Enter and Space activation, `Semantics` with a role and label, the focus ring, and the hover and press tints.

| Component | Replaces | Built from | Call sites |
|---|---|---|---|
| `TpPressable` | `InkWell` | `FocusableActionDetector`, `GestureDetector`, `AnimatedContainer` tint | 11, including the 2 currently asserting sites. Remove no-op `onTap: () {}` (`selected_attachments.dart:28`, `chat_widget.dart:221`). |
| `TpIcon` | `Icons.*`, `Icon` | `SvgPicture.asset` with `ColorFilter`; adds 6 SVGs drawn to match the existing stroke style | 7 |
| `TpButton` (`primary`, `ghost`, `danger`) | `ElevatedButton`, `TextButton`, `Button` | `TpPressable` | 25 `Button` and 6 `TextButton` |
| `TpIconButton` | `IconButton`, `VisualDensity` | `TpPressable` with a fixed hit size that reproduces today's compact desktop density; required `semanticLabel`, optional `tooltip` and `toggled` | 27 |
| `TpTooltip` | Material `Tooltip` | `RawTooltip`; opens on hover after 500 ms and on keyboard focus; exposes `Semantics.tooltip` | 7 |
| `TpSwitch` | `Switch`, `CustomSwitch` | `TpPressable` and `CustomPaint`; `Semantics(toggled:)` | 9 |
| `TpSlider` | `Slider`, `SliderThemeData`, `CustomTrackShape` | Horizontal drag and tap, `Actions` for arrow keys (1%) and Page Up/Page Down (10%), `Semantics(slider:, onIncrease:, onDecrease:)`; value bubble shown while dragging; no track padding | 8 |
| `TpTabs` | `TabController`, `TabBar`, `TabBarView` | `PageController`/`PageView` and a tab row; left/right arrow keys; selected semantics | 1 |
| `TpSpinner`, `TpAvatar`, `TpDivider`, `TpChip` | `CircularProgressIndicator`, `CircleAvatar`, `Divider`, ad hoc chips | `RepeatingAnimationBuilder` with `CustomPaint`; `DecoratedBox` | 2, 3, 2, 2 |
| `TpTextField` (`outlined`, `bare`) | `TextField`, `InputDecoration`, `TextInput` | `EditableText` with a painted notched outline and floating label; error, hover, focus, disabled, obscured, and multiline states; `TpTextSelectionControls` (accent handles on touch devices); `contextMenuBuilder` that uses `SystemContextMenu` on iOS where supported and a `TpContextMenu` toolbar everywhere else | 14 `TextInput`, plus `chat_widget.dart:158`, `profiles.dart:345`, and `logs.dart:24` |
| `TpSelectableText` | `SelectableText`, the replacement `ThemeData()` in `message_item.dart:47` | `SelectableRegion` with the same controls and menu | 2 |
| `TpContextMenu` | `CustomPositionedDialog`, Material selection toolbars | `RawMenuAnchor` (arrow-key navigation, Esc to close, dismiss on outside tap) | Attachment menu, text menus |
| `TpSelect<T>` | `DropdownMenu`, `DropDown` | `RawMenuAnchor` and a `TpTextField`-styled trigger; Enter, Space, or Down opens it; arrow keys move; type-ahead; Esc closes | 8 |
| `TpDialog`, `showTpDialog` | `showDialog`, `AlertDialog`, `SimpleDialog`, `Dialog`, `DialogRoute` | `RawDialogRoute` with the `scrim` barrier and the app's own barrier label; slots for title, body, and actions; focus trapped in the dialog and restored on close; Esc closes | 13 |
| `TpToast`, `TpToastHost` | `ScaffoldMessenger`, `SnackBar` | `OverlayPortal` host in the shell; queue; `SemanticsService.announce`; duration per call, default 2.5 s (`room_widget.dart:115` keeps its 1 s) | 3 |
| `TpColorPicker` | `flutter_colorpicker` | Saturation/value square drawn with `CustomPaint`, a hue strip that reuses `TpSlider`, an alpha strip if the overlay colors need one, a preview swatch, and a hex `TpTextField` | 1 |
| `TelepathyShell` | `MaterialApp`, `Scaffold`, `MaterialPageRoute` | `WidgetsApp` with `color`, `textStyle` (Nunito, `textPrimary`), `pageRouteBuilder` (`TpPageRoute`), `DefaultWidgetsLocalizations`, `TpScrollBehavior`, `DefaultSelectionStyle`, `AnimatedTelepathyTheme`, and `TpToastHost`; pages are `ColoredBox(bgApp)` | 2 |

Component APIs expose constructor parameters and callbacks only, with no mutable public fields. The token types are transparent immutable value types by design.

---

## Migration Stack

Each PR stacks on the previous one, starting from #120. Each PR also shrinks the import allowlist and removes the suppressions for the files it finishes. "Goldens" means the screen-level golden suite added in PR 1.

### PR 1. Safety net

- **Shell split:** move theme and app construction out of `TelepathyApp` into `TelepathyShell`, still on `MaterialApp`. Tests cannot pump `TelepathyApp` because its `initState` calls `windowManager` on desktop.
- **Test harness:** add `test/support/app_shell_harness.dart` with `pumpInShell(tester, child, {providers, size})`, built on `TelepathyShell`. Move the 11 test files that pump `MaterialApp` and `test/widgets/home/support/layout_harness.dart` onto it.
- **Test fixes that must land before any widget changes:**
  - Rewrite the four vacuous `findsNothing` assertions in `call_controls_test.dart` to check observable dialog text or semantics.
  - Replace index-based `IconButton` taps and `find.byTooltip` with `find.bySemanticsLabel` or keys.
- **Golden baseline:** add `test/goldens/` with a `golden` tag, rendered with the bundled Nunito font and the SVG-aware asset bundle from the layout harness. Cover:
  - the mock scenarios (`demo`, `room-active`, `empty`) at 1280 × 800 and 400 × 800
  - every settings section
  - the add-contact and add-room dialogs
  - the color picker
  - chat with messages and attachments
  - the error, update, and accept-call dialogs
  - hover and focus states for buttons, rows, and the menu
- **Enforcement:** add `test/architecture/design_system_test.dart`. It scans `lib/` (excluding `lib/core/rust/`) and `test/` for Material, Cupertino, `material_ui`, and `cupertino_ui` imports and for `deprecated_member_use` suppressions. It fails on any file missing from the allowlist and on any allowlisted file that no longer needs its entry, so the list can only shrink.
- **Import swaps:** move the 8 files that need only an import change to `widgets.dart`.
- **Color picker characterization:** record what the current picker produces for the overlay settings, including the color, alpha, and hex values, so PR 7 can prove its replacement matches.
- **Verify:** the suite stays at 167 passing and 2 skipped, plus the new tests; analyze stays clean; the baseline goldens are committed.

### PR 2. Tokens

- Add `lib/ui/theme/` (`TelepathyTheme`, `TpThemeData`, and the token groups) and install it through `MaterialApp.builder`.
- Derive `ThemeData` from the tokens, so the two themes cannot drift apart while both exist.
- Replace all 53 `Theme` reads and 45 `Colors` references with tokens, using exact current values.
- Rewrite `test/core/theme/app_theme_test.dart` against `TpThemeData`, covering the accent and hover derivation and `lerp`.
- **Verify:** goldens show zero pixel differences.

### PR 3. Foundations

- Add `TpPressable`, the focus ring, `TpIcon` and the six new SVGs, `TpDivider`, `TpSpinner`, `TpAvatar`, `TpChip`, and `TpScrollBehavior`. The scroll behavior is installed through `ScrollConfiguration` in the builder.
- Replace all `InkWell`, `Divider`, `CircularProgressIndicator`, `CircleAvatar`, and `Icons` uses. This fixes the two dialog `InkWell` assertions.
- Collapse the duplicate status colors and chip radii.
- **Verify:** component tests for hover, press, focus ring, keyboard activation, disabled state, and semantics; a regression test that opens the attachment menu without throwing; reviewed golden diffs.

### PR 4. Buttons and tooltips

- Add `TpButton`, `TpIconButton`, and `TpTooltip`.
- Move the 25 `Button`, 6 `TextButton`, and 27 `IconButton` sites onto them, delete `widgets/common/button.dart`, and update test lookups to `TpIconButton` or semantics labels.
- **Verify:** layout tests pass unchanged, which confirms that the fixed hit sizes reproduce today's compact density; tooltips work on hover and focus; reviewed golden diffs.

### PR 5. Toggles, sliders, and tabs

- Add `TpSwitch`, `TpSlider`, and `TpTabs`.
- Move the 9 `CustomSwitch`, 8 `Slider`, and 1 `TabBar` site onto them, and delete `custom_switch.dart`, `CustomTrackShape`, and the slider and switch themes. The switch thumb bug at `app_theme.dart:54` goes away with this change.
- **Verify:** drag, tap-to-seek, keyboard steps, and semantics value tests for the slider; the existing screenshare and audio settings tests; swipe and arrow-key tests for tabs; reviewed golden diffs.

### PR 6. Text

- Add `TpTextField`, `TpSelectableText`, `TpTextSelectionControls`, and `TpContextMenu`.
- Migrate `TextInput` (delete the wrapper) and the three direct `TextField`s, unifying the underline and borderless variants into `outlined` and `bare`. Migrate both `SelectableText` sites and the right-click attachment menu.
- **Verify:**
  - Widget tests for typing, submit, obscured text, error text, focus traversal with Tab, copy, cut, paste, and select-all shortcuts, and the context menu on secondary click.
  - Manual passes on Linux desktop (the repo's `linux-gui-debugging` skill with `lib/mock_main.dart`) and on Android and iOS for handles and the toolbar, plus a web check.
  - This PR carries the most regression risk, so it ships alone.

### PR 7. Overlays and the color picker

- Add `TpSelect`, `TpDialog`/`showTpDialog`, `TpToast`/`TpToastHost`, and `TpColorPicker`.
- Move:
  - the 8 `DropDown` sites (delete the wrapper)
  - all 13 `showDialog` and 2 `DialogRoute` sites, including the `dialog_utils.dart` helpers with their 30 callers
  - the 3 snackbars, through a temporary host until PR 8
- Replace `flutter_colorpicker` and remove it from `pubspec.yaml`.
- **Verify:**
  - Esc and barrier-dismiss behavior.
  - Focus trap and restore.
  - The accept-call prompt through `navigatorKey`.
  - The update-available dialog.
  - Toast queueing and announcements.
  - Dropdown keyboard navigation.
  - Color picker round-trip with the hex value and the overlay settings.
  - Reviewed golden diffs.

### PR 8. Shell and removal

- Swap `MaterialApp` for `WidgetsApp` in `TelepathyShell`, replace `Scaffold` and `MaterialPageRoute` (`call_controls.dart:388`, `home_page.dart:26`) with `TpPageRoute` and plain pages, and delete `lib/core/theme/app_theme.dart`.
- Move the remaining test imports to `widgets.dart`, empty the allowlist, extend the architecture test to fail if `uses-material-design` returns, and remove that flag from `pubspec.yaml`.
- **Verify:**
  - `flutter analyze --fatal-infos --fatal-warnings` and the full suite, run once.
  - Goldens.
  - Android back pops a dialog first and then the settings route.
  - No debug-error text style appears anywhere, which confirms `DefaultTextStyle` covers routes and overlays.
  - `flutter build web`, then check that `rg MaterialIcons build/web/assets/FontManifest.json` returns nothing.
  - A Linux screenshot pass across every scenario.

---

## Verification Strategy

- **Goldens are the visual contract.** They render on Linux only, which matches the `ubuntu-latest` CI test job. Capture them with `flutter test --tags golden --update-goldens` and check them with `flutter test --tags golden`. Intended changes are re-captured in the PR that makes them and reviewed as image diffs. PR 2 must produce zero diffs.
- **Behavior tests target real widgets.** They use the semantics labels the app already exposes (for example `End call icon`) and component types, and they cover the five scenarios from the test policy: happy path, invalid input (empty and unicode text, slider bounds), disabled state, failures from downstream callbacks, and edge cases (long labels, zero-width layouts).
- **The architecture test** guards R1, R7, and R8 in the existing `flutter test test` CI step. No workflow change is needed.
- **Manual checks** with the mock backend take Linux screenshots at the end of PRs 3 through 8. The Linux build still compiles `telepathy-core` through cargokit, so expect a slow first build. PR 6 and PR 8 also need device checks on Android and iOS.

---

## Risks

| Risk | Mitigation |
|---|---|
| Text editing regresses: mobile handles, IME composing, web selection, accessibility | Keep `EditableText` as the engine and customize only the chrome; ship PR 6 alone; test on devices |
| Spacing drifts once `VisualDensity` and Material minimum sizes are gone | Use explicit hit and padding sizes that reproduce today's computed sizes; the existing layout tests fail on drift |
| Keyboard and screen-reader behavior silently regresses | One `TpPressable` base for every interactive component; semantics assertions in every component test |
| Golden noise from font or SVG loading | Use the existing layout harness's font loader and asset bundle; tag goldens and run them on Linux only |
| The SDK deletes Material before the stack lands | Fall back to `dart fix --code=migrate_design_widgets` for the files that remain |
| The color picker misses features the overlay settings rely on | Characterize the current picker's output (color and alpha) in a test in PR 1 before replacing it |

---

## Open Questions

- Button corners: this plan uses 10 px to match fields and panels. Keeping today's pill shape is a one-token change.
- Dialog surface: this plan uses `bgPanel` (`0xFF191919`) with a subtle border, matching the add-entry dialog. The alternative is `bgRaised`.
- Toast placement: bottom center as proposed, or the top-right corner on wide desktop layouts.




