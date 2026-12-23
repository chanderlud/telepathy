# SEC-020 — Pub resolution in CI, release and Cargokit builds is not bound to the reviewed lockfiles

**Final status (2026-12-23): fixed in part.** CI, the three installer scripts and the repository's Cargokit runner resolve Pub with `--enforce-lockfile`, which is the check. The copy of Cargokit inside the `super_native_extensions` package still resolves its own build tool without a lockfile on every native build. Only that package can change it. Branch: `security-10-build`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: On the application path a pubspec.yaml change that the committed lockfile no longer satisfies must be merged and tagged without anyone noticing the missing lockfile update, and a hostile or compromised dependency release or registry response must fall inside the unlocked range. The Cargokit runner is unlocked on every native build, but its direct dependencies are exact-pinned, leaving only transitive versions and content hashes to build-time selection.; impact medium: The reviewed-lockfile boundary into release artifacts is unenforced: installers, bundles, the APK and the web build can embed dependency code that pubspec.lock does not identify, the provenance attestation covers those artifacts, and no reviewer or CI signal records the substitution. Realising code execution from it needs the second hostile actor; the demonstrated effect is unreviewed dependency selection in the release pipeline.) |
| Confidence | high: Every current workflow, script, Cargokit runner and native build wiring line was read, and the cited diffs contain no Pub lock enforcement. The same three fail-first tests independently reran red on the application, CI/installer and Cargokit paths. The Pub drift mechanism was previously reproduced offline with dummy packages and was not repeated in this wave. |
| Fingerprint | `ci-pub-resolution-not-bound-to-reviewed-lockfiles` |
| Review chain | reproduced by GLM 5.4 (v26) → final check by GLM 5.4 (f148) |
| Coverage units |  |

## Where the defect is

**Root cause.** Pub resolution on every build and release path runs without --enforce-lockfile (and, for the ARM64 release job and Cargokit's runner, without any lockfile-bound resolution at all), and neither CI nor release.yml verifies that pubspec.lock still matches pubspec.yaml after resolution. The release gate validates only that the tag resolves to the CI head SHA and that CI succeeded, so a manifest edit that skipped lockfile review becomes build-time dependency selection by the registry.

**Intended behaviour.** Every Pub resolution that feeds a build, test or release must fail when pubspec.yaml and the committed pubspec.lock disagree ('flutter pub get --enforce-lockfile' on each pub get, or an equivalent 'git diff --exit-code pubspec.lock' guard), and the Cargokit build-tool runner must resolve against a committed lockfile, so that dependency code in published artifacts is exactly the reviewed set.

### Trace
- **entrypoint** `.github/workflows/build-flutter.yml` (129) — The reusable build that CI runs for pushes, pull requests and v* tags executes 'flutter pub get' without --enforce-lockfile. pubspec.yaml at the checked-out commit is contributor-controlled; when it disagrees with pubspec.lock, Pub re-resolves the affected dependencies from the registry instead of failing.
- **propagation** `.github/workflows/build-flutter.yml` (200) — 'flutter build <target> --release' compiles the freshly resolved packages into the Windows, Android, Linux, web, iOS and macOS binaries; the macOS/iOS/Linux/Windows builds also run Cargokit's run_build_tool, whose own 'dart pub get' has no lockfile.
- **propagation** `.github/workflows/build-flutter.yml` (275) — actions/upload-artifact@v7 uploads the binaries built from the unlocked resolution; no step compares pubspec.lock before and after resolution.
- **propagation** `.github/workflows/release.yml` (86) — The gate requires a successful push-triggered CI run on a v* branch and that the tag resolves to the CI head SHA (:54); it never checks dependency resolution. The artifacts of that run are downloaded unchanged.
- **propagation** `.github/workflows/release.yml` (201) — actions/attest-build-provenance@v2 signs provenance over dist/*, i.e. over the artifacts whose dependency set was selected outside pubspec.lock.
- **sink** `.github/workflows/release.yml` (207) — softprops/action-gh-release@v2 publishes the installers, bundles and APK built from dependency code the reviewed lockfile does not identify.

### Evidence
- `pubspec.lock` (1) — The reviewed application lockfile: every hosted package is pinned by version and sha256; it is only honoured while it already satisfies pubspec.yaml.
- `.github/workflows/build-flutter.yml` (73) — pubspec.lock is only hashed into the pub-cache key (hashFiles('pubspec.lock')); the same holds for smoke.yml:102. No workflow enforces it.
- `.github/workflows/ci.yml` (63) — Lint job runs 'flutter pub get' without --enforce-lockfile; the same form recurs at :89 (Check FRB Bindings) and :174 (Test Flutter, followed by 'flutter test test' at :177).
- `.github/workflows/build-linux-arm64.yml` (99) — The Linux ARM64 release job runs 'flutter_distributor release' (which drives flutter build and its implicit, unlocked pub get) with no pub get step anywhere in the workflow; release.yml:61-63 calls it with the validated SHA.
- `.github/workflows/release.yml` (54) — The strongest control on the path: the tag must resolve to the CI head SHA. It binds artifact identity to the commit, not to the reviewed dependency set.
- `scripts/build-linux-installers.sh` (47) — Local release-installer path runs 'flutter pub get' without lock enforcement before flutter_distributor; scripts/build-macos-installer.sh:56 and scripts/build-windows-installer.ps1:47 repeat it.
- `rust_builder/cargokit/run_build_tool.sh` (23) — Writes a new pubspec.yaml (build_tool_runner depending on build_tool by path) into CARGOKIT_TOOL_TEMP_DIR; build_tool/pubspec.lock is never copied or referenced. run_build_tool.cmd:18-29 does the same.
- `rust_builder/cargokit/run_build_tool.sh` (75) — The runner executes dart pub get --no-precompile with no lockfile (retry path :88; run_build_tool.cmd:80 and :88).
- `rust_builder/cargokit/build_tool/pubspec.yaml` (14) — Maintainer comment: direct dependencies are exact-pinned 'on purpose because the bundle_tool_runner doesn't have pubspec.lock'. This bounds direct versions only; the 40 transitive packages and all content hashes in build_tool/pubspec.lock are not bound.
- `rust_builder/cargokit/build_tool/pubspec.lock` (1) — A committed lockfile for build_tool exists but no script resolves against it.
- `rust_builder/linux/CMakeLists.txt` (11) — apply_cargokit wires run_build_tool into every Linux flutter build; likewise windows/CMakeLists.txt:12, android/build.gradle:52, macos/rust_builder.podspec:32 and ios/rust_builder.podspec:36 (via build_pod.sh:52). rust_builder is a path plugin of the app (pubspec.yaml:13-14).
- `test/sec_ci_pub_lockfile_enforcement_test.dart` (102) — Red test: asserts that every pub get in the release workflows carries --enforce-lockfile and that a workflow driving a Flutter build has one; fails first at .github/workflows/build-flutter.yml:129 (same checks for CI/installer scripts at :112 and the Cargokit runner at :122).

## Mechanism

Every command that resolves the Flutter application's Pub dependencies for a build or release omits --enforce-lockfile: 'flutter pub get' in build-flutter.yml (the reusable workflow that builds the tag artifacts), ci.yml (three jobs), smoke.yml and scripts/build-linux-installers.sh, build-macos-installer.sh and build-windows-installer.ps1. No later step rejects a rewritten pubspec.lock; the only 'git diff' in CI checks generated FRB bindings. build-linux-arm64.yml, which release.yml calls for the Linux ARM64 packages, runs flutter_distributor (and therefore flutter build's implicit pub get) with no explicit pub get at all. When pubspec.yaml on the tagged commit disagrees with the committed pubspec.lock, the release build resolves the affected dependencies from the registry at build time instead of failing, so published artifacts can contain dependency code that pubspec.lock does not identify; release.yml then attests and publishes those artifacts. Cargokit's runner (rust_builder/cargokit/run_build_tool.sh and .cmd, executed by every native flutter build through rust_builder's CMake, Gradle and podspec wiring) writes a fresh pubspec.yaml into a temp directory and runs 'dart pub get --no-precompile' with no lockfile, so the committed build_tool/pubspec.lock is never read; its direct dependencies are exact-pinned in the manifest as a deliberate partial compensation, but transitive versions and content hashes are chosen at build time. Reproduced offline with Flutter 3.50.1 / Dart 3.14.0: with a stale lock, 'flutter pub get --offline' exited 0 and rewrote the lock to the newly selected path or version, while '--enforce-lockfile' exited 65 ('Unable to satisfy pubspec.yaml using pubspec.lock') and left the lock byte-identical.

## Reproduction (fails on current master)

- Tests: `sec_ci_pub_lockfile_enforcement sec_release_builds_bind_pub_resolution_to_the_reviewed_lockfile`, `sec_ci_pub_lockfile_enforcement sec_every_ci_and_installer_pub_get_enforces_the_lockfile`, `sec_ci_pub_lockfile_enforcement sec_cargokit_runner_resolves_from_a_committed_lockfile`
- Files: `test/sec_ci_pub_lockfile_enforcement_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_ci_pub_lockfile_enforcement_test.dart
```

- Native interface and input: A contributor who can get a pubspec.yaml change merged and tagged without a lockfile update (or a maintainer who makes that mistake), combined with whatever pub.dev serves for the unlocked range at build time. No runtime peer or network access to the app is involved; the target is the integrity of the dependency set in released artifacts.

- Payload / fixture: `scratch/pub-drift/app: dummy path packages a/ and b/ (both dummy_dependency 1.0.0, a Dart file printing A or B); pubspec.yaml switched from path ../a to path ../b with pubspec.lock left stale at ../a`; `scratch/pub-drift/hosted: pubspec.yaml with meta '>=1.15.0 <1.17.0' (locked at 1.16.0) changed to '>=1.17.0 <2.0.0' with pubspec.lock left stale; resolved offline from the local pub cache, which holds`; `test/sec_ci_pub_lockfile_enforcement_test.dart: static assertions over the real workflow and script files`

Observed result: All three recorded tests exited red. Release resolution reported build-flutter.yml:129 and the missing enforced resolution in build-flutter.yml and build-linux-arm64.yml. CI and installer resolution reported ci.yml:63, :89 and :174, smoke.yml:106, build-linux-installers.sh:47, build-macos-installer.sh:56 and build-windows-installer.ps1:47. Cargokit reported unlocked dart pub get at run_build_tool.sh:75 and :88 and run_build_tool.cmd:80 and :88. The earlier offline mechanism checks observed unlocked Pub resolution rewrite path and hosted locks, while --enforce-lockfile failed with exit 65 and preserved the stale locks.

## Conditions

- For the application path, the attacker must be able to land a pubspec.yaml change on the tagged commit without a matching pubspec.lock update: a contributor whose pull request is merged and tagged, or a maintainer by mistake. The release gate checks only tag-to-SHA provenance and CI success, so nothing catches the drift.
- pubspec.yaml must disagree with pubspec.lock so that a locked version no longer satisfies the manifest (a raised minimum, a new dependency, a changed path). A pure range widening keeps the locked version and was observed as a passing control case.
- The substituted version comes from pub.dev (or the configured hosted URL) at build time; harm requires a hostile or compromised dependency release or registry within the constraint range. The missing control removes the review and the sha256 binding that would otherwise block it.
- Runs on every GitHub Actions build with Flutter 3.50.1 and on every maintainer machine running the installer scripts; the Cargokit runner executes on every native flutter build (Linux, Windows, Android, iOS, macOS).

## Suggested fix

Make every Pub resolution on a build or release path fail closed on manifest/lockfile drift: add --enforce-lockfile to each flutter pub get / dart pub get in CI and the installer scripts, add a lockfile-enforced pub get before flutter_distributor in the ARM64 workflow, and make the Cargokit runner resolve against a committed lockfile. For Cargokit the simplest correct form is to resolve and run the tool from rust_builder/cargokit/build_tool itself ('dart pub get --enforce-lockfile' where the committed pubspec.lock lives) or to commit a portable lockfile for the generated runner and copy it into CARGOKIT_TOOL_TEMP_DIR before 'dart pub get --enforce-lockfile'; copying build_tool/pubspec.lock alone would not match the runner because the runner adds the build_tool path entry. Keep test/sec_ci_pub_lockfile_enforcement_test.dart as the guard; a 'git diff --exit-code pubspec.lock' step after pub get is an acceptable addition.

Suggested changes:

- `.github/workflows/build-flutter.yml`:

```rust
# lines 128-129 (every job of the matrix)
      - name: Get Packages
        run: flutter pub get --enforce-lockfile
```

- `.github/workflows/build-linux-arm64.yml`:

```rust
# insert before 'Build and package in Ubuntu' (line 58)
      - name: Get Packages
        run: flutter pub get --enforce-lockfile

      - name: Build and package in Ubuntu ${{ matrix.ubuntu }}
```

- `.github/workflows/ci.yml`:

```rust
# lines 62-63 (Lint Flutter), 88-89 (Check FRB Bindings) and 173-174 (Test Flutter)
      - name: Get Packages
        run: flutter pub get --enforce-lockfile
```

- `.github/workflows/smoke.yml`:

```rust
# lines 105-106
      - name: Get Packages
        run: flutter pub get --enforce-lockfile
```

- `scripts/build-linux-installers.sh` — flutter pub get --enforce-lockfile
- `scripts/build-macos-installer.sh` — flutter pub get --enforce-lockfile
- `scripts/build-windows-installer.ps1` —     & $flutter.Path pub get --enforce-lockfile
- `rust_builder/cargokit/run_build_tool.sh`:

```rust
# Resolve the tool inside build_tool/, where the committed pubspec.lock lives, and
# compile its real entry point instead of the lockless generated runner (lines 73-78;
# mirror the same change in the exit-code-253 retry block at 86-92 and in run_build_tool.cmd).
# Run pub get if needed.
if [ ! -f "$PACKAGE_HASH_FILE" ]; then
    ( cd "$BUILD_TOOL_PKG_DIR" && "$DART" pub get --enforce-lockfile )
    "$DART" compile kernel "$BUILD_TOOL_PKG_DIR"/bin/build_tool.dart -o bin/build_tool_runner.dill
    echo "$PACKAGE_HASH" > "$PACKAGE_HASH_FILE"
fi
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
