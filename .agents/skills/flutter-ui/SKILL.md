---
name: flutter-ui
description: Add or restyle Telepathy Flutter screens and design-system components. Covers tokens, interaction, widget and golden tests, and checking UI dependencies.
---

# Flutter UI

## Components and tokens

- Import `package:flutter/widgets.dart` and `package:telepathy/ui/ui.dart` in screens. Check the exports in `lib/ui/ui.dart` for an existing component before adding one.
- Put a reusable control in `lib/ui/components/tp_<name>.dart`, give it a `Tp` prefix, and export its public API from `lib/ui/ui.dart`. Keep widget configuration in final fields, expose actions through callbacks, and keep mutable interaction state in a private `State` class.
- Keep `lib/ui/` independent of screens, controllers and other app code. Imports there are limited to the Dart SDK, Flutter, `flutter_svg` and the design system itself. Pass app values and callbacks in at the call site.
- Read `context.tp` below the shell's theme. Use `colors`, `type`, `radii`, `space`, `motion` and `focus` for design values. Add a missing token in `lib/ui/theme/`. For an animation, pass the motion duration through `motion.scaled` with `disableAnimations: MediaQuery.maybeDisableAnimationsOf(context) ?? false`.
- Build button-like controls on `TpPressable` for hover, press, keyboard activation, the focus ring and semantics. `TpPressable.builder` passes the interaction states to a custom visual. See `TpButton` for a nullable activation callback and `TpIconButton` for an icon with an accessible label. For a continuous gesture, see how `TpSlider` handles dragging, keyboard steps and adjustable semantics. A control that paints its own ring, such as a slider or a picker strip, mixes in `TpFocusHighlightMixin` from `lib/ui/foundation/tp_focus_ring.dart` instead of tracking focus and highlight mode itself.

## Test the control where it runs

- For a component, pump `tpTestApp(home: ...)` from `test/ui/support.dart`. It installs the theme on a `WidgetsApp` and can include a toast host. TelepathyTheme.of reports a missing theme in debug builds, so pump components inside it rather than a bare `WidgetsApp`.
- For a screen or dialog flow, use `pumpInShell` from `test/support/app_shell_harness.dart` with the needed providers. For the real home layout, use `Harness.create()`, `setCanvasSize` and `pumpApp` from `test/widgets/home/support/layout_harness.dart`.
- Drive controls by visible text or semantics. `test/support/control_finders.dart` supplies `buttonOf`, `textFieldLabelled`, `toggleIn` and `findSlider`, so tests can keep finding the action when its widget type changes. Check the resulting value, focus, navigation or semantics.
- Nunito loads automatically under `test/goldens/`. Elsewhere, use `setUpAll(Harness.loadAppFont)` for production text metrics. After a UI change, compare the screen and component images on Linux with the CI Flutter version. [Golden test guide](../../../test/goldens/README.md)

## Vet a new UI dependency

Locate the candidate version's package root in `.dart_tool/package_config.json` after dependency resolution, or inspect its published source before adding it. Search its own `lib/` for imports and exports of `package:flutter/material.dart`, and trace the widgets you would use for requirements such as a `Material` ancestor or `MaterialLocalizations`. Reject a package that imports Material or needs those ancestors. Add the rejected package name to the banned pubspec list in `test/architecture/design_system_test.dart`. That test checks named dependencies and app imports. Pump an accepted component in `tpTestApp` to exercise it under the same widgets-only root.
