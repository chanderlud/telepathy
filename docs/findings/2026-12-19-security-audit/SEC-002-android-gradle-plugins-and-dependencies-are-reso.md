# SEC-002 — Android Gradle plugins and dependencies are resolved at build time with no verification-metadata.xml or lockfile, and the APK is published

**Final status (2026-12-22): fixed in part.** The Gradle download is verified by checksum and the unused Android Gradle Plugin 7.3.1 is gone. Per-artifact verification is closed without a change, because plugin versions are exact and the APK is debug-signed. Branch: `security-10-build`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood low: Exploitation requires compromise of a repository serving the resolved graph (or another principal able to make such a repository serve attacker-controlled bytes for a selected coordinate) and a later build; an ordinary Telepathy contributor or peer cannot reach this path. Release impact additionally requires a v* tag build.; impact high: Attacker-influenced build-classpath and APK bytes can deliver arbitrary code to users who install the published telepathy-<ver>-android.apk and execute code inside the windows-2022 build job; the provenance attestation covers the result without recording the resolved artifact set, so no reviewer or CI signal records the substitution.) |
| Confidence | high: Every cited current Gradle, CI and release line was read at source HEAD 932bdfc3, and git diff 4b98197d HEAD showed no Android dependency-verification or locking change. git ls-files still has no verification metadata or lockfile, and the corrected regression test independently reran red for that missing control. Artifact substitution was not executed offline. |
| Fingerprint | `android/gradle-dependency-resolution-unverified-and-unlocked` |
| Review chain | reproduced by abliteration large-v2 (v30) → final check by GLM 5.4 (f148) |
| Coverage units |  |

## Where the defect is

**Root cause.** android/settings.gradle, android/build.gradle and android/app/build.gradle resolve every Gradle plugin and Maven dependency at build time with no dependency verification (no tracked android/gradle/verification-metadata.xml), no lockfile and no repository-mode restriction, so the bytes executed on the build classpath and packed into the published APK are bound only by the repository servers' content at build time.

**Intended behaviour.** Every Gradle plugin and Maven artifact that enters the Android build classpath or the APK runtime graph must be bound to a reviewed checksum: from android/, generate and commit gradle/verification-metadata.xml with sha256 checksums so Gradle dependency verification is active in CI and local builds. The regression test must recognize Gradle's actual <sha256 value="..."> entries. Optionally restrict project repositories with dependencyResolutionManagement { repositoriesMode FAIL_ON_PROJECT_REPOS } so plugin modules cannot add unreviewed repositories.

### Trace
- **entrypoint** `android/settings.gradle` (12) — Plugin resolution uses google(), mavenCentral() and gradlePluginPortal(); no verification-metadata.xml or lockfile exists in the tree, so artifact bytes are accepted as served.
- **propagation** `android/settings.gradle` (21) — Only the top-level plugin versions are pinned (flutter-plugin-loader 1.0.0, AGP 9.3.1, Kotlin 2.4.20); there is no dependencyResolutionManagement block restricting project repositories.
- **propagation** `android/build.gradle` (5) — google() and mavenCentral() are added to every project without RepositoriesMode.FAIL_ON_PROJECT_REPOS, so plugin subprojects may add further repositories and classpath entries.
- **propagation** `rust_builder/android/build.gradle` (14) — The in-repo rust_builder module declares its own buildscript classpath com.android.tools.build:gradle:7.3.1, resolved unverified from google()/mavenCentral() at each build.
- **propagation** `android/app/build.gradle` (4) — dev.flutter.flutter-gradle-plugin includes every Flutter plugin's Android module and its Maven dependencies; the app itself declares no dependencies block, so the APK Maven runtime graph is resolved at build time.
- **propagation** `.github/workflows/build-flutter.yml` (200) — On windows-2022, the CI caller builds an APK for every push to master, v* tag and pull_request; the command selects --release for tags and --debug otherwise, downloading and executing the resolved build classpath and packing the resolved runtime graph.
- **propagation** `.github/workflows/build-flutter.yml` (231) — The tag-built app-release.apk (or app-debug.apk on other events) is moved to telepathy.apk and uploaded at lines 273-285 with actions/upload-artifact@v7.
- **propagation** `.github/workflows/release.yml` (119) — publish_release renames the artifact to telepathy-<ver>-android.apk.
- **propagation** `.github/workflows/release.yml` (201) — actions/attest-build-provenance@v2 attests the APK digest to the workflow commit; no resolved Gradle artifact set is recorded.
- **sink** `.github/workflows/release.yml` (207) — softprops/action-gh-release@v2 publishes the APK built from unverified, unlocked inputs as a release asset.

### Evidence
- `android/settings.gradle` (12) — Repositories google(), mavenCentral(), gradlePluginPortal(); no verification metadata anywhere in the tree (git ls-files has no verification-metadata.xml, gradle.lockfile, libs.versions.toml).
- `android/settings.gradle` (21) — Exact plugin versions are the only pinning control; no dependencyResolutionManagement block.
- `android/build.gradle` (5) — allprojects repositories without FAIL_ON_PROJECT_REPOS.
- `rust_builder/android/build.gradle` (14) — Second AGP version (7.3.1) on the module buildscript classpath, resolved at build time.
- `android/app/build.gradle` (65) — flutter { source '../..' } pulls plugin modules; no dependencies block in the file.
- `.github/workflows/build-flutter.yml` (200) — flutter build apk selects --release on v* tags and --debug on master pushes and pull requests, with no --offline or verification flag.
- `.github/workflows/release.yml` (119) — APK renamed and published as telepathy-<ver>-android.apk.
- `.github/workflows/release.yml` (201) — Provenance attestation binds digest to commit only.
- `.github/workflows/build-flutter.yml` (13) — contents: read permission and no secrets in the mobile build job bound the impact to code inclusion and in-job execution.
- `test/sec_android_gradle_verification_test.dart` (35) — Red test asserting the security property (dependency verification metadata committed with real sha256 checksums) fails on current code: 'android/gradle/verification-metadata.xml is not tracked by git: Gradle plugin and dependency bytes are accepted as served'.
- `.github/workflows/ci.yml` (3) — CI triggers on pushes to master, v* tags and pull requests; lines 321-324 invoke the reusable build-flutter.yml workflow.
- `android/app/build.gradle` (54) — The release build type uses signingConfigs.debug.
- `test/sec_android_gradle_verification_test.dart` (51) — The corrected test recognizes standard Gradle <sha256 value="..."> entries at lines 51-53. The current red result therefore comes from the missing tracked metadata, not a checksum-parser false positive.

## Mechanism

The Android build names google(), mavenCentral() and gradlePluginPortal() (android/settings.gradle:12-16, android/build.gradle:4-9) and pins only the three top-level plugin versions (settings.gradle:20-22). No gradle/verification-metadata.xml, gradle.lockfile, version catalog or dependencyLocking exists in the tree, and settings.gradle has no dependencyResolutionManagement block, so plugin modules included by the Flutter Gradle plugin can declare their own repositories and buildscript classpath (rust_builder/android/build.gradle:6-16 does, adding com.android.tools.build:gradle:7.3.1). android/app/build.gradle declares no dependencies block, so the complete Maven runtime graph of the APK is produced at build time from POMs. The CI caller runs build-flutter.yml on pushes to master, v* tags and pull requests (ci.yml:3-9, 321-324); build-flutter.yml:198-200 builds the APK on windows-2022, using --release for tags and --debug otherwise. The APK is uploaded as an artifact (build-flutter.yml:229-231, 273-285), and release.yml publishes the tag-built APK as telepathy-<ver>-android.apk with a Sigstore provenance attestation that records no resolved artifact set. A compromised Maven repository serving the resolved graph can change bytes that the CI job executes on the build classpath and packs into the APK without any repository change for a reviewer to see. The mobile job holds only a read-only GITHUB_TOKEN and the APK is debug-key signed, so the effect is unauthorized code inclusion in the published app and code execution inside the build job, not signing-key disclosure.

## Reproduction (fails on current master)

- Test: `sec_android_gradle_dependencies_are_verification_bound`
- Files: `test/sec_android_gradle_verification_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_android_gradle_verification_test.dart
```

- Native interface and input: An operator of a compromised Maven repository serving the resolved Gradle graph whose bytes are served to the windows-2022 APK build job; the job executes build-classpath artifacts, packs runtime artifacts into the APK, and release.yml publishes the tag-built result as an official release asset.

- Payload / fixture: `A byte-modified copy of an artifact in the resolved build classpath or runtime graph served by a compromised repository in place of the reviewed bytes`; `test/sec_android_gradle_verification_test.dart static assertion that android/gradle/verification-metadata.xml is tracked, plus its checksum-text check that needs the correction described in remediatio`

Observed result: The recorded regression test exited 1. Its single violation was: android/gradle/verification-metadata.xml is not tracked by git: Gradle plugin and dependency bytes are accepted as served. The assertion at test/sec_android_gradle_verification_test.dart:72 failed at the same missing control, while the corrected checksum parser remains at lines 51-53. No artifact substitution or live release was attempted.

## Conditions

- An operator of a compromised google(), mavenCentral(), gradlePluginPortal() or plugin-module-declared repository can control bytes served for the resolved coordinates. An ordinary Telepathy contributor or peer cannot reach this path; an ordinary artifact publisher would additionally need the repository to serve its bytes for a coordinate selected by the build.
- The resolved plugin and runtime graph comes from POMs outside the repository (Flutter plugin modules and their transitive Maven dependencies), bound only by repository content at build time.
- CI runners (windows-2022 for the APK) have network access to the named Maven repositories; no verification step or lockfile constrains what is downloaded.
- The substituted bytes must be served when a build resolves and downloads the affected artifact; the workflow has no dependency-verification step that would reject unreviewed bytes.

## Suggested fix

Enable Gradle dependency verification for the Android build. From android/, run ./gradlew --write-verification-metadata sha256, review and commit gradle/verification-metadata.xml with checksums for every resolved plugin and dependency artifact, and remove any blanket trusted-artifacts exclusion. Keep the corrected test/sec_android_gradle_verification_test.dart, which recognizes standard <sha256 value="..."> entries, as the regression guard. Optionally add dependencyResolutionManagement with RepositoriesMode.FAIL_ON_PROJECT_REPOS and move shared repositories there, moving or deliberately accepting rust_builder's separate buildscript repositories.

Suggested changes:

- `android/gradle/verification-metadata.xml` — New file generated from android/ with ./gradlew --write-verification-metadata sha256 containing <verification-metadata> with reviewed sha256 checksums for every resolved plugin and dependency artifact and no blanket trusted-artifacts exclusion.
- `test/sec_android_gradle_verification_test.dart` — Replace the sha256- RegExp with a check for standard Gradle entries, for example: final sha256Count = RegExp(r'<sha256\s+[^>]*value="[0-9a-fA-F]{64}"').allMatches(xml).length;

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
