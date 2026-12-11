---
title: Startup Failures the Smoke Jobs Could Not See
date: 2026-12-08
category: docs/solutions/runtime-errors/
module: Rust logging setup and smoke workflow
problem_type: runtime_error
component: platform_integration
severity: high
symptoms:
  - "iOS: Unhandled Exception: PanicException(initializing rolling file appender failed ... Read-only file system), and no window is drawn."
  - "macOS in CI: Unhandled Exception: PlatformException(Unexpected security result code, Code: -34018, Message: A required entitlement isn't present.), and no window is drawn."
  - "Every smoke job is green while the app's log holds 'Unhandled Exception' on every run."
root_cause: logic_error
resolution_type: code_fix
related_components:
  - rust/telepathy-core/src/flutter/logging.rs
  - .github/workflows/smoke.yml
  - lib/main.dart
  - lib/controllers/profiles_controller.dart
tags: [smoke, ci, startup-crash, tracing, ios, macos, keychain, bash, errexit]
---

# Startup Failures the Smoke Jobs Could Not See

## Problem

The smoke workflow exists to prove that the built app starts on every platform. Its steps matched the app's log with `! grep -E '...' app.log` under `set -e`. Bash exempts a command whose status is inverted with `!` from `errexit`, so a match never failed the step, and the iOS step did not read the app's log at all. Every smoke job was green while the macOS log held `Unhandled Exception` on each run.

Once a match failed the step, two start-up failures showed at once, both older than the design-system migration:

- **iOS.** `rust_set_up` created the daily trace file in the working directory with `tracing_appender::rolling::daily`, which panics when the file cannot be created. The working directory of an iOS app is the read-only root. Android had been excluded from file logging for the same reason (see the [Android start-up chain](android-native-build-and-startup-chain-2026-08-03.md)); iOS was not. The panic escaped `main()` before `runApp`, so the app never drew a window.
- **macOS in CI.** The CI build is unsigned, because the runner has no certificate. `flutter_secure_storage` uses the data protection keychain on macOS by default, and that keychain refuses an app whose code signature carries no keychain entitlement. `main()` awaits the creation of the first profile, which writes its keypair, so the app stopped there.

## Solution

- **Logging never fails the start-up.** The trace file is created through `RollingFileAppender::builder().build(dir)`, which returns a result instead of panicking. When no file can be created the reason goes to stderr and the logs go to the Dart stream alone, as Android's already do.
- **The smoke jobs fail on a logged start-up error.** Each step runs `if grep -E "$STARTUP_ERRORS" app.log; then exit 1; else test "$?" -eq 1; fi`, so a match fails and an unreadable log cannot pass as a clean one. The iOS step reads the simulator's system log for the app's own process.
- **The app starts without a keychain and says so.** When secure storage throws while `ProfilesController` loads the profiles, the controller keeps that session's profiles in memory, along with the profile index it would otherwise write to preferences, so the profiles saved by an earlier start are left alone. The app then opens with a temporary profile and a dialog says that profiles, contacts and rooms will be lost on quit. Only an error thrown by secure storage starts this mode; any other start-up failure still stops `main()`. Signing the artifact ad hoc with the app's own keychain group was tried first: macOS killed the process at launch, because those entitlements count only with a provisioning profile.

A negated command under `set -e` is not an assertion. Write the failure out.

## Test coverage

`rust/telepathy-core/src/flutter/logging.rs` builds the trace file appender in a writable directory and in a read-only one. The second fails with the same panic if the builder's result is ignored again. `test/controllers/profiles_controller_test.dart` starts the profiles against a keychain that refuses every call with `-34018`: with saved profiles in the index, and on a first start. Both start session-only and leave the saved index as it was. A failed preferences write at start-up still fails `init`. The smoke jobs cover the rest: launch each platform's artifact, keep it alive for thirty seconds, and fail on any logged start-up error. [Smoke workflow](../../../.github/workflows/smoke.yml)
