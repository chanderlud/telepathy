---
title: Restoring UI behavior when moving from MaterialApp to WidgetsApp
date: 2026-12-08
category: docs/solutions/ui-bugs/
module: Flutter design system and app shell
problem_type: ui_bug
component: frontend_stimulus
severity: medium
symptoms:
  - "The attachment context menu threw No Material widget found."
  - "The switch thumb rendered black and keyboard focus could disappear with a mouse connected."
  - "A keyboard could cover content that used to resize automatically."
  - "Opening Settings in the mock app crashed."
root_cause: logic_error
resolution_type: code_fix
related_components:
  - lib/ui/shell/telepathy_shell.dart
  - lib/ui/foundation/tp_pressable.dart
  - lib/ui/components/controls/tp_switch.dart
  - lib/widgets/chat/attachments/attachment_menu.dart
  - lib/mock_main.dart
tags: [flutter, widgetsapp, material, keyboard-insets, focus, mock-backend]
---

# Restoring UI behavior when moving from MaterialApp to WidgetsApp

## Problem

During the design-system migration, the home screen could render correctly while a secondary click, a keyboard appearing, or a trip to Settings exposed a missing ancestor or service.

## Solution

- **Attachment menu.** An `InkWell` in the old popup required a `Material` ancestor and threw `No Material widget found.` on opening. The attachment now opens `showTpContextMenu` on secondary press and supplies `TpMenuItem` actions. The menu is a transparent modal route, so a click outside closes it without reaching the control underneath.
- **Switch color.** The old thumb resolver captured a context above `MaterialApp`. Reading `Theme.of(context)` there picked up fallback colors and produced a black thumb. `TpSwitch` paints a white knob and reads its track and hover colors from `context.tp` beneath the shell's theme.
- **Keyboard insets.** `Scaffold` resized the page body for the keyboard and Material's `Dialog` included `viewInsets` in its outer padding. Home and the Settings route now pad their content by `MediaQuery.viewInsetsOf(context).bottom`. Dialogs and the toast host sit outside that page padding, so they add the keyboard inset themselves: `TpDialog` pads by `MediaQuery.viewInsetsOf(context)` and removes the inset below its surface, and a toast rises by the larger of the safe area and the keyboard.
- **Hover and focus.** The highlight callbacks on `FocusableActionDetector` depend on highlight mode. They can stay silent after touch input or when tabbing with a mouse connected. `TpPressable` tracks pointer entry and exit with `MouseRegion`, listens to `onFocusChange`, and shows the ring when the control has focus in `FocusHighlightMode.traditional`.
- **Mock Settings.** The mock entry point could render Home but lacked the `NetworkSettingsController` consumed by Settings. `lib/mock_main.dart` now loads the bundled Rust library, initializes that controller with its Rust-backed configuration, and provides it above the app with the other controllers. Both entry points build their provider list with `appProviders` in `lib/app/app_providers.dart`, whose arguments are all required.

## Test coverage

The chat widget test opens the attachment menu with a secondary mouse press and checks for the Copy action before releasing the button. The core controls test attaches a mouse, presses Tab and checks that the focus ring is visible. Both exercise an input sequence a resting screenshot cannot show. [Chat tests](../../../test/widgets/chat/chat_widget_test.dart) · [Core control tests](../../../test/ui/components/controls/tp_controls_test.dart)

The dialog and toast tests set a keyboard inset and check that the action row and the message stay above it. The settings provider test opens every settings section on the provider list the entry points share. [Dialog tests](../../../test/ui/components/overlay/tp_dialog_test.dart) · [Toast tests](../../../test/ui/components/overlay/tp_toast_test.dart) · [Settings provider test](../../../test/app/app_providers_test.dart)
