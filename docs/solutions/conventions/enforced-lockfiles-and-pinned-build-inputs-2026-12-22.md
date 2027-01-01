---
title: Fail CI When a Lockfile Drifts and Pin What Has No Lockfile
date: 2026-12-22
category: docs/solutions/conventions/
module: CI and release workflows
problem_type: convention
component: tooling
severity: medium
applies_when:
  - "Adding a cargo, pub, pip or cargo install step to a workflow or script"
  - "Adding a GitHub Action from outside the actions/ organization"
tags: [ci, lockfile, supply-chain, github-actions, dependabot, osv]
---

# Fail CI When a Lockfile Drifts and Pin What Has No Lockfile

Findings: [SEC-002](../../findings/2026-12-19-security-audit/SEC-002-android-gradle-plugins-and-dependencies-are-reso.md),
[SEC-003](../../findings/2026-12-19-security-audit/SEC-003-cargo-dependencies-are-built-without-enforcing-r.md),
[SEC-007](../../findings/2026-12-19-security-audit/SEC-007-mutable-action-tags-reach-release-artifacts-and-.md),
[SEC-008](../../findings/2026-12-19-security-audit/SEC-008-release-builds-execute-mutable-and-unbound-toolc.md),
[SEC-014](../../findings/2026-12-19-security-audit/SEC-014-system-test-discovery-images-use-mutable-tags-wi.md),
[SEC-015](../../findings/2026-12-19-security-audit/SEC-015-ci-resolves-unreviewed-python-dependencies-and-e.md),
[SEC-020](../../findings/2026-12-19-security-audit/SEC-020-pub-resolution-in-ci-release-and-cargokit-builds.md).

## Problem

The repository committed Cargo and Pub lockfiles, but CI ran plain `cargo` and
`flutter pub get`. Both re-resolve silently when a manifest and its lockfile
disagree. Tools without a lockfile were chosen by a movable name: actions by tag,
ARM64 Flutter by the `stable` branch, `wasm-pack` and `flutter_distributor` by
"latest", and the web toolchain by `nightly`. The tests installed unpinned Python packages and
ran them as root, and their service images were chosen by tag.

## Solution

- Put `--locked` on the Clippy step that the app builds, system tests and releases
  wait for. Add it to entry points outside that gate: the Flutter test library,
  `system-tests/build.sh`, `gen-certs.sh` and each `cargo install`.
- Use `flutter pub get --enforce-lockfile` on every CI resolve and in the installer scripts.
  One gate is not enough for Pub, which otherwise accepts a changed content hash.
- Cargokit generated a runner package around `build_tool`, and no lockfile described it.
  `run_build_tool` now runs a copy of `build_tool` with its committed lockfile. The copy
  finds the scripts through `CARGOKIT_DIR`, which the Android linker wrapper needs.
- Pin third-party actions to a commit with a version comment. Dependabot updates them
  and `.github/scripts/tests/test_action_pins.py` rejects a tag.
- Install Python packages from `system-tests/requirements.txt` with `--require-hashes`. Keep
  one lock, because pip checks every package once any entry has a hash.
- Pin service images by the multi-architecture index digest.
- Scan every lockfile against OSV on a schedule.

## Pitfalls

- `super_native_extensions` brings its own Cargokit, which still resolves without a lockfile
  and builds with Rust `stable`.
- Copying a lockfile into a package that depends on the locked one by path does not work.
  Pub sees different direct dependencies and refuses it.
- Pin Flutter before enforcing the Pub lockfile. The SDK pins some packages, so a
  different SDK can make the enforced resolve fail.
- Do not add a `cargokit.yaml` to pass `--locked`. Its presence makes Cargokit
  default to Rust `stable` and ignore `RUSTUP_TOOLCHAIN`.
- `cargo update -p X --precise` can move unrelated dependency edges. Review the
  lockfile diff.
