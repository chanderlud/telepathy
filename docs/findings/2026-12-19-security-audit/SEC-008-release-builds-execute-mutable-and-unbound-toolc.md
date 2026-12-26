# SEC-008 — Release builds execute mutable and unbound toolchain inputs

**Final status (2026-12-23): fixed in part.** ARM64 Flutter, `wasm-pack`, `flutter_distributor` and the web nightly toolchain have fixed versions. The ARM64 build still takes its Ubuntu image and Flutter by tag, runs the current rustup installer and installs Rust `stable` for `super_native_extensions`, as every native build does. Those stay movable, because pinning them would freeze security updates or need a change in that plugin, and the publishers are trusted already. No test, because it could only match workflow text. Branch: `security-10-build`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood low: Exploitation requires control or compromise of a trusted upstream writer or distribution channel and a later Telepathy tag build; an ordinary Telepathy contributor or peer cannot reach this path.; impact high: Attacker-influenced executable build tools can alter packages that the trusted workflow attests and publishes, potentially delivering arbitrary code to users of one or more release targets.) |
| Confidence | high: Every cited current source handoff and all changes since 4b98197d were read. Commit 6879c8a5 is visible at the exact default toolchain lines, while commit 580dcf23 and current line 89 prove the remaining mutable stable toolchain. The corrected fail-first tests were committed and rerun red offline, including the local dummy SDK advance. No claim is made that an upstream is compromised or that a live release was affected. |
| Fingerprint | `github-release-mutable-build-tools` |
| Review chain | reproduced by Kimi k3.1-pro (v25) → final check by GLM 5.4 (f148) |
| Coverage units |  |

## Where the defect is

**Root cause.** Release workflows bind the Telepathy source commit and now bind only the primary ARM64 Rust compiler to an exact version. They still resolve other executable SDKs and build tools through mutable branches, tags, channels, and unversioned package installs, including a second ARM64 stable Rust toolchain required by a plugin. These inputs execute without a repository-reviewed commit, exact locked package resolution, or independently pinned digest, and their outputs are uploaded for publication.

**Intended behaviour.** Every executable tool or SDK that produces a release artifact must be bound in reviewed Telepathy source to immutable content and verified before execution. Repeating a build of the same Telepathy SHA must not select different upstream build code merely because a branch, tag, channel, or unversioned package resolution changed.

### Trace
- **entrypoint** `.github/workflows/build-linux-arm64.yml` (63) — FLUTTER_REF is the mutable upstream stable branch, so an upstream writer can change the SDK selected by an otherwise unchanged release build.
- **propagation** `.github/workflows/build-linux-arm64.yml` (69) — Docker uses --pull=always at line 69 and selects ubuntu:$UBUNTU_VERSION by tag at line 75 rather than by a reviewed image digest.
- **propagation** `.github/workflows/build-linux-arm64.yml` (86) — The rustup installer is streamed into sh without a repository-pinned digest. Line 87 selects the exact default 1.99.1 toolchain, but line 89 additionally installs mutable stable for super_native_extensions.
- **propagation** `.github/workflows/build-linux-arm64.yml` (93) — The workflow clones the current head of Flutter stable and immediately places the resulting Flutter SDK on PATH.
- **propagation** `.github/workflows/build-linux-arm64.yml` (95) — flutter_distributor is activated without an exact version or locked tool resolution and is executed at line 99.
- **propagation** `.github/workflows/build-linux-arm64.yml` (99) — flutter_distributor executes and its DEB, RPM, and application bundle outputs are moved into the artifact directory at lines 100-102.
- **propagation** `.github/workflows/build-linux-arm64.yml` (106) — The packages produced by the mutable tools are uploaded for the privileged release job at lines 105-110.
- **propagation** `.github/workflows/release.yml` (103) — The release job downloads the ARM64 artifacts from the current release run.
- **propagation** `.github/workflows/release.yml` (167) — The ARM64 packages are moved into dist under their public release filenames.
- **sink** `.github/workflows/release.yml` (207) — The files in dist, including artifacts built with the mutable executable inputs, are uploaded to the GitHub Release by softprops/action-gh-release@v2 with a contents-write token.

### Evidence
- `.github/workflows/release.yml` (54) — The release gate requires the resolved tag SHA to equal CI's head SHA; this strong source-identity control does not constrain subsequent tool resolution.
- `.github/workflows/build-linux-arm64.yml` (63) — FLUTTER_REF is stable rather than a full immutable Flutter commit.
- `.github/workflows/build-linux-arm64.yml` (75) — Docker uses --pull=always at line 69 and selects ubuntu:$UBUNTU_VERSION without @sha256 at line 75.
- `.github/workflows/build-linux-arm64.yml` (86) — The rustup installer is piped directly to sh. Line 87 uses the exact default RUSTUP_TOOLCHAIN, but line 89 still installs mutable stable for the plugin toolchain.
- `.github/workflows/build-linux-arm64.yml` (93) — The current head of Flutter's stable branch is cloned at build time.
- `.github/workflows/build-linux-arm64.yml` (95) — flutter_distributor is activated without an exact version and executed at line 99.
- `.github/workflows/build-flutter.yml` (153) — The Linux x64 tag build also activates flutter_distributor without an exact version.
- `.github/workflows/build-flutter.yml` (157) — wasm-pack has neither an exact package version nor --locked; only flutter_rust_bridge_codegen has an exact version.
- `.github/workflows/build-flutter.yml` (161) — Web setup selects an undated nightly toolchain.
- `web/build_web.sh` (1) — The web build again selects floating nightly and executes wasm-pack at line 3.
- `.github/workflows/release.yml` (141) — The release consumes Linux x64 packages from the validated tag CI run; lines 167 and 193 likewise consume ARM64 and web outputs.
- `.github/workflows/release.yml` (200) — Build-provenance attestation covers dist files but does not verify that their executable build inputs were immutable.
- `.github/workflows/release.yml` (207) — The dist files are published as release assets by softprops/action-gh-release@v2 at lines 207-213.
- `test/ci/sec_github_release_mutable_build_tools_test.dart` (6) — The corrected policy regression test requires immutable image, installer, SDK, package, and toolchain bindings. It recognizes the exact default RUSTUP_TOOLCHAIN at lines 29-32 and rejects a remaining mutable rustup stable install at lines 33-38. The rerun still reports eight violations.
- `test/ci/sec_github_release_mutable_build_tools_test.dart` (77) — The local-Git regression test at lines 77-185 repeats the workflow's shallow stable-branch clone before and after a dummy upstream branch advance and fails when the executable SDK commit changes; its first assertion is at line 174.
- `.github/workflows/build-linux-arm64.yml` (25) — Commit 6879c8a5a651264f15603bc5734761791abf162b adds the exact default RUSTUP_TOOLCHAIN 1.99.1, consumed by the rustup installer at line 87. This is the completed part of the toolchain fix.
- `.github/workflows/build-linux-arm64.yml` (89) — Commit 580dcf23278764316060af33fc4b18e91506158a adds rustup toolchain install stable for super_native_extensions, leaving a second mutable compiler input after the default was pinned.

## Mechanism

The ARM64 release workflow now pins its default Rust toolchain to 1.99.1 through RUSTUP_TOOLCHAIN (build-linux-arm64.yml:23-25, used at :86-87; commit 6879c8a5a651264f15603bc5734761791abf162b), but the fix is incomplete. The same container step still installs mutable stable for super_native_extensions at lines 83-89 (commit 580dcf23278764316060af33fc4b18e91506158a), pulls an Ubuntu tag, streams an unverified rustup installer, clones Flutter stable, and activates unversioned flutter_distributor. Linux x64 also activates unversioned flutter_distributor, while web installs unversioned wasm-pack and uses floating nightly. The release gate validates the Telepathy tag SHA and CI run, and the publisher attests the final files, but neither control binds these executable inputs. The corrected local dummy-repository test still confirms that the unchanged stable selector resolves to different executable SDK commits; the source trace completes the path to release assets.

## Reproduction (fails on current master)

- Tests: `sec_release_toolchains_use_immutable_inputs`, `sec_flutter_ref_is_immutable_across_release_builds`
- Files: `test/ci/sec_github_release_mutable_build_tools_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/ci/sec_github_release_mutable_build_tools_test.dart
```

- Native interface and input: A lower-trust upstream writer, or an attacker who compromises that writer or distribution channel, changes only the content behind a mutable build-tool reference before a Telepathy tag build. The attacker has no Telepathy source or release credentials.

- Payload / fixture: `A local dummy Flutter repository whose stable branch advances from commit A with a harmless bin/flutter marker-A tool to commit B with only marker-B.`; `Current workflow selectors: exact default RUSTUP_TOOLCHAIN 1.99.1 plus a second rustup stable install, FLUTTER_REF=stable, ubuntu:$UBUNTU_VERSION, an unverified rustup installer, unversioned flutter_d`

Observed result: Both the original and corrected runs exited 1 with both intended failures. After the correction, the policy assertion still reported eight missing controls; the Rust violation now reads Every ARM64 Rust toolchain must use an exact release because line 89 installs mutable stable even though the default at lines 25 and 87 is exact. The other violations cover the Ubuntu digest, rustup installer verification, Flutter commit, both distributor activations, wasm-pack, and dated nightly. The local clone assertion again compared different HEADs and failed with The same Telepathy source and FLUTTER_REF resolved to a new SDK commit.

## Conditions

- An attacker must control or compromise a writer or distribution channel for one of the mutable upstream inputs; no Telepathy repository write access is required.
- The upstream reference must resolve to attacker-influenced content when a release build installs or clones its tools.
- A maintainer must create a v* tag and the normal CI and release gates must complete so the affected artifacts are published.
- The release workflows run as committed with access to the named upstream services and without an additional external tool-pinning control.

## Suggested fix

Complete the partial Rust pin and bind every other release tool before it executes. Keep RUSTUP_TOOLCHAIN at an exact release for the default ARM64 compiler, and make super_native_extensions use that exact toolchain or another exact reviewed release instead of installing mutable stable at build-linux-arm64.yml:89. Pin Ubuntu with @sha256, download rustup to a file and verify a repository-reviewed SHA-256 before running it, set FLUTTER_REF to a full reviewed commit and explicitly check it out, and replace unversioned flutter_distributor activation with an exact package version and committed locked tool resolution. In build-flutter.yml, use the same locked distributor setup, install wasm-pack with an exact version and --locked, and select an exact dated nightly. Set the identical dated nightly in web/build_web.sh. Keep the corrected regression test to reject future floating executable inputs.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
