---
title: Discarded Network Settings Stayed Live and Stored
date: 2026-12-25
category: docs/solutions/ui-bugs/
module: Flutter network settings
problem_type: ui_bug
component: frontend_stimulus
severity: medium
symptoms:
  - "Failed to save or apply network settings: Instance of 'DartError'"
  - "Settings the user discarded after a failed save are still in use after a restart"
root_cause: logic_error
resolution_type: code_fix
related_components:
  - lib/screens/settings/sections/networking/networking.dart
  - lib/controllers/network_settings_controller.dart
  - rust/telepathy-core/src/engine/runtime/manager/mod.rs
  - rust/telepathy-core/src/flutter/mod.rs
tags: [flutter, networking, settings, restart, relay, offline]
---

# Discarded Network Settings Stayed Live and Stored

Finding: API-04 of the [backend design audit](../../findings/2026-12-25-backend-design-audit/README.md).

## Problem

A save changes the live settings, stores them and restarts the session manager. Any restart
error left the new settings live and stored, while the page called the save failed and offered
to discard it. Leaving the page changed nothing.

Two different failures looked the same to Dart. The core can refuse a restart, for example
during a call, and then nothing has changed. It can also accept the restart and fail to
connect, and then it keeps retrying with the new settings.

## Solution

`TelepathyHandle::begin_manager_restart` refuses or replaces the runtime at once, and
`ManagerRestart::applied` waits for the result.

> **Updated 2026-12-26.** The settings cross to the core as one plain `NetworkSettings` value, through
> `apply_network_settings`. An error means that nothing changed, and names the setting that could not
> be read if there is one. A result with a `connection_error` means that the core keeps the settings
> and cannot connect with them yet. Dart no longer edits a shared configuration object, so there is
> no state between the two to undo.

| Failure | Live and stored settings | Page |
| --- | --- | --- |
| Refused, or the settings could not be stored | The previous ones | Shows the error and keeps the input as unsaved |
| Accepted, but it cannot connect | The new ones | Saved, with a notice that the app is offline until it connects |

![The offline notice above the network settings](network-settings-offline.png)

Settings that cannot connect are kept on purpose. They are right for someone who sets up a
relay while offline.

## Prevention

- Report whether an operation changed anything together with its error, so the caller knows
  whether there is something to undo.
- Hand settings over whole. Setters on a shared object leave a mix of old and new values behind
  when a later one fails.
- `NetworkSettingsController.applyNetworkSettings` stores the settings first, so a failed write
  changes nothing in the core, and puts the previous ones back after a refusal.
