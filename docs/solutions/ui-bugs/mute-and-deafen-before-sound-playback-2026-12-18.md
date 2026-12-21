---
title: Mute and deafen take effect before sound playback
date: 2026-12-18
category: docs/solutions/ui-bugs/
module: Flutter call controls
problem_type: ui_bug
component: frontend_stimulus
severity: low
symptoms:
  - The microphone or speaker stays on while the toggle sound loads.
  - Deafening and undeafening play each other's sound.
root_cause: async_timing
resolution_type: code_fix
related_components:
  - lib/widgets/call/call_controls.dart
  - lib/controllers/state_controller.dart
tags: [flutter, audio, mute, deafen, widget-test]
---

# Mute and deafen take effect before sound playback

Mute and deafen used to load a sound asset and open playback before
updating the icon or calling the backend. A second press while the sound
loaded saw the old state. The deafen handler also selected the sound for
the opposite transition.

The handlers update the controller and backend synchronously, then load
and play the sound for the state applied by that press. A later press can
take effect while sound playback from an earlier press is still pending.

The ux-4 tests hold sound loads open and check the controls and bridge
calls before releasing them. The deafen test also checks the two sound
paths and presses Undeafen while the first sound is still loading. [Widget tests](../../../test/widgets/call/mute_deafen_sounds_test.dart)
