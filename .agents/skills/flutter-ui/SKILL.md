---
name: flutter-ui
description: Build Telepathy Flutter screens and design-system components. Use when adding, restyling or testing UI, or when considering a new UI dependency.
---

# Flutter UI

## Components and tokens

- Import `package:flutter/widgets.dart` and `package:telepathy/ui/ui.dart` in screens. Check the exports in `lib/ui/ui.dart` for an existing component before adding one. `test/architecture/design_system_test.dart` rejects Material and Cupertino imports and any suppression of `deprecated_member_use`.
- Put a reusable control in `lib/ui/components/tp_<name>.dart`, give it a `Tp` prefix, and export its public API from `lib/ui/ui.dart`. Keep widget configuration in final fields, expose actions through callbacks, and keep mutable interaction state in a private `State` class.
- Keep `lib/ui/` independent of screens, controllers and other app code. Imports there are limited to the Dart SDK, Flutter, `flutter_svg` and the design system itself. Pass app values and callbacks in at the call site.
- Read `context.tp` below the shell's theme. Use `colors`, `type`, `radii`, `space`, `motion` and `focus` for design values. Add a missing token in `lib/ui/theme/`. For an animation, pass the motion duration through `motion.scaled` with `disableAnimations: MediaQuery.maybeDisableAnimationsOf(context) ?? false`.
- Build button-like controls on `TpPressable` for hover, press, keyboard activation, the focus ring and semantics. `TpPressable.builder` passes the interaction states to a custom visual. See `TpButton` for a nullable activation callback and `TpIconButton` for an icon with an accessible label. For a continuous gesture, see how `TpSlider` handles dragging, keyboard steps and adjustable semantics. A control that paints its own ring, such as a slider or a picker strip, mixes in `TpFocusHighlightMixin` from `lib/ui/foundation/tp_focus_ring.dart` instead of tracking focus and highlight mode itself.
- Answer platform questions with `tpIsDesktop` and `tpIsApple` from `lib/ui/foundation/tp_platform.dart`, exported from `lib/ui/ui.dart`, instead of adding a private copy.
- `TpPageRoute` gives every pushed page the iOS edge-swipe back gesture. A `PopScope(canPop: false)` switches the swipe off without a prompt, so handle the blocked pop where the scope is installed; `lib/screens/settings/view.dart` shows the pattern.

## Test the control where it runs

- For a component, pump `tpTestApp(home: ...)` from `test/ui/support.dart`. It installs the theme on a `WidgetsApp` and can include a toast host. TelepathyTheme.of reports a missing theme in debug builds, so pump components inside it rather than a bare `WidgetsApp`.
- For a screen or dialog flow, use `pumpInShell` from `test/support/app_shell_harness.dart` with the needed providers. For the real home layout, use `Harness.create()`, `setCanvasSize` and `pumpApp` from `test/widgets/home/support/layout_harness.dart`.
- Screens read controllers from the provider tree. Add a new provider to `appProviders` in `lib/app/app_providers.dart` as a required argument. `lib/main.dart`, `lib/mock_main.dart` and the mock-backend app harness in `test/support/mock_app.dart` all call it, so each fails to compile until it passes the new value.
- Drive controls by visible text or semantics. `test/support/control_finders.dart` supplies `buttonOf`, `textFieldLabelled`, `toggleIn` and `findSlider`, so tests can keep finding the action when its widget type changes. Check the resulting value, focus, navigation or semantics.
- Use `setUpAll(Harness.loadAppFont)` or `setUpAll(loadNunito)` from `test/ui/support.dart` when a test depends on production text metrics.
- Work that waits on the platform, a background isolate or the network can outlive the call or screen it started in. Read the call generation before the first `await`, pass it along, and compare it before attaching, editing or reporting anything, and in every catch. In a widget test, make a held `Completer` in the test body rather than in `setUp`, and wait for a background read by alternating `tester.runAsync` with `tester.pump()` until a predicate holds. [Chat work that outlives its call](../../../docs/solutions/runtime-errors/chat-work-outlives-its-call.md)

## Check it in the running app

After a visual change, look at the affected screens in the app (`flutter run -t lib/mock_main.dart`, or the `linux-gui-debugging` skill without a display) and include screenshots in the pull request. The repository has no pixel-comparison tests, so nothing else catches a visual regression.

Also start the app once after changing how it is wired. CI's launch checks fail when it logs a framework exception in its first 30 seconds, including the missing-theme report.

## Read-only text that can be copied

`TpSelectableText` is skipped by Tab traversal, like Material's `SelectableText`; passing `focusNode` puts the row back in Tab order. A pointer selects with a drag, a double-click or a long press, and the menu copies. Assistive technology gets an activate action that copies on every platform, and iOS and Android also list a named Copy action; the semantic long press itself is delivered only on Android and by Linux AT-SPI. Keyboard-only users cannot select these rows yet.

## Vet a new UI dependency

Locate the candidate version's package root in `.dart_tool/package_config.json` after dependency resolution, or inspect its published source before adding it. Search its own `lib/` for imports and exports of `package:flutter/material.dart`, and trace the widgets you would use for requirements such as a `Material` ancestor or `MaterialLocalizations`. Reject a package that imports Material or needs those ancestors. Add the rejected package name to the banned pubspec list in `test/architecture/design_system_test.dart`. That test checks named dependencies and app imports. Pump an accepted component in `tpTestApp` to exercise it under the same widgets-only root.
