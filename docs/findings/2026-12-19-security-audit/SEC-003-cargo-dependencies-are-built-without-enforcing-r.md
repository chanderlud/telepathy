# SEC-003 — Cargo dependencies are built without enforcing reviewed lockfiles

**Final status (2026-12-22): fixed.** CI passes `--locked`, so a lockfile that does not match its manifest fails the build. That is the check. Branch: `security-10-build`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: Requires a manifest change reaching CI or a tag without a matching lockfile update; reviewer error or a malicious PR can produce this drift, and CI does not detect it.; impact high: Dependency code not identified by the reviewed lockfile can be compiled into official release binaries and web assets that are attested and published; in the worst case a registry compromise combines with the drift to substitute dependency code.) |
| Confidence | high: Every claimed current command and release handoff was read, the diff was checked for each cited file, and the fail-first test reran red with all nine violations. The newly pinned compiler toolchain does not add Cargo lock enforcement. The lockfile-rewrite mechanism was previously reproduced offline and was not repeated in this wave. |
| Fingerprint | `ci-cargo-resolution-not-bound-to-reviewed-lockfiles` |
| Review chain | reproduced by abliteration large-v2 (v27) → final check by GLM 5.4 (f148) |
| Coverage units |  |

## Where the defect is

**Root cause.** Direct CI Cargo commands (.github/workflows/ci.yml clippy at line 47, cargo build at lines 165 and 310, cargo nextest at lines 207 and 213), system-tests/build.sh:9, system-tests/relay/gen-certs.sh:9, web/build_web.sh:3 (wasm-pack, which forwards extra options to cargo build), and rust_builder/cargokit/build_tool/lib/src/builder.dart:148-176 (RustBuilder.build; cargo build at line 157) all invoke Cargo without --locked, and no workflow or script diffs Cargo.lock after resolution, so manifest-lock disagreement silently triggers dependency re-resolution instead of a build failure.

**Intended behaviour.** Every Cargo dependency resolution that produces test or released binaries must run in locked mode against the committed Cargo.lock files (or an equivalent post-resolution lockfile-diff gate must fail the build), so that a manifest change without a matching reviewed lockfile update fails the build rather than silently selecting new dependency versions.

### Trace
- **entrypoint** `.github/workflows/build-flutter.yml` (198) — The tag-capable native Flutter build step enters platform build logic whose Cargokit integration compiles telepathy-core.
- **propagation** `rust_builder/cargokit/cmake/cargokit.cmake` (74) — Windows and other CMake builds invoke run_build_tool with build-cmake; Gradle and Apple wrappers reach the same RustBuilder implementation.
- **propagation** `rust_builder/cargokit/build_tool/lib/src/builder.dart` (157) — RustBuilder invokes cargo build at line 157 with manifest, package, target, and release arguments but no --locked, allowing rust/Cargo.lock to be regenerated. The new RUSTUP_TOOLCHAIN selection at lines 138-145 changes compiler selection only.
- **propagation** `.github/workflows/build-flutter.yml` (273) — The native artifacts produced after unlocked Rust dependency resolution are uploaded without a Cargo.lock difference check.
- **propagation** `.github/workflows/release.yml` (86) — The release job consumes the exact CI artifacts after its tag and head-SHA gate but performs no dependency-lock validation.
- **sink** `.github/workflows/release.yml` (206) — Rust dependency code selected outside the reviewed lockfile can be incorporated into release assets and then attested and published.

### Evidence
- `rust/Cargo.lock` (1) — The workspace commits its Cargo dependency resolution, including package versions and checksums.
- `.github/workflows/ci.yml` (165) — The Flutter-test native library build uses cargo build without --locked; clippy (line 47), nextest (lines 207 and 213), and the matrix release build (line 310) likewise omit it.
- `web/build_web.sh` (3) — The web Rust library is compiled through wasm-pack, which forwards its trailing options to cargo build, without --locked.
- `system-tests/build.sh` (9) — The CI system-test CLI build permits Cargo.lock updates instead of failing on manifest-lock drift.
- `system-tests/relay/gen-certs.sh` (9) — The separate relay-certgen package has its own committed Cargo.lock but cargo run is invoked without --locked.
- `.github/workflows/build-flutter.yml` (54) — Cargo caches are keyed by lockfile hashes, but these cache controls do not assert that build resolution leaves the lockfile unchanged.
- `.github/workflows/release.yml` (200) — The downloaded native and web artifacts receive provenance attestation before publication, extending the unlocked resolution into release output.
- `test/sec_ci_cargo_lockfile_test.dart` (71) — Red test asserting locked resolution on every release-relevant Cargo/wasm-pack path fails on current master with nine violations.

## Mechanism

A contributor-controlled Cargo manifest change that reaches CI or a tag without a matching lockfile update causes Cargo to re-resolve dependencies instead of failing: every direct cargo build/clippy/nextest/run command in CI and installer scripts, the Cargokit RustBuilder used by every Flutter native target build, and the wasm-pack web build omit --locked, and no workflow or script rejects Cargo.lock changes after resolution. The re-resolved dependency versions, chosen from registry metadata rather than the reviewed lockfile, are compiled into native and web artifacts that the release job downloads, attests, and publishes. The protected resource is the dependency identity of released binaries. The later toolchain change selects Rust 1.99.1 for CI and Cargokit but does not constrain Cargo dependency resolution.

## Reproduction (fails on current master)

- Test: `sec_ci_cargo_resolution_is_locked`
- Files: `test/sec_ci_cargo_lockfile_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_ci_cargo_lockfile_test.dart
```

- Native interface and input: A contributor (or registry attacker combined with a manifest-only change) who can change a Cargo manifest that reaches CI without a matching lockfile update; on a v* tag push, the resulting binaries are published as official release assets.

- Payload / fixture: `Manifest requirement widened from a pinned version to a range compatible with a newer registry version, with the committed Cargo.lock left stale`; `test/sec_ci_cargo_lockfile_test.dart static scan of every release-relevant cargo/wasm-pack invocation for --locked`

Observed result: The recorded regression test exited 1 and listed the same nine unlocked paths: ci.yml lines 47, 165, 207, 213 and 310; system-tests/build.sh:9; system-tests/relay/gen-certs.sh:9; web/build_web.sh:3; and Cargokit RustBuilder.build. The final Cargokit violation is visible at builder.dart:157. The earlier offline mechanism check observed unlocked cargo build update serde 1.0.202 to 1.0.230 and rewrite Cargo.lock, while --locked exited 101 and left the stale lock unchanged.

## Conditions

- A contributor able to open a pull request or push a v* tag (for the release path, an owner-approved tag push) controls rust/Cargo.toml or another Cargo manifest.
- Dependency re-resolution consults the crates.io registry index, so registry content controls which versions are newly selected after manifest-lock drift.
- A manifest change reaches CI without a matching Cargo.lock update (drift between manifest and reviewed lockfile).
- CI runners have network access to crates.io, so newer or substituted versions than the reviewed lockfile pins can be selected during re-resolution.

## Suggested fix

Require locked resolution for every Cargo invocation that produces test or release artifacts. Add --locked to the direct cargo commands in .github/workflows/ci.yml, system-tests/build.sh, and system-tests/relay/gen-certs.sh; add --locked to Cargokit RustBuilder.build’s cargo arguments in rust_builder/cargokit/build_tool/lib/src/builder.dart (for example after ‘build’); and add --locked to wasm-pack’s trailing cargo options in web/build_web.sh. The red test test/sec_ci_cargo_lockfile_test.dart then passes and guards the property.

Suggested changes:

- `.github/workflows/ci.yml` — Add --locked to cargo clippy, the telepathy_core library build, both nextest invocations, and the matrix cargo build.
- `rust_builder/cargokit/build_tool/lib/src/builder.dart` — Insert --locked in the cargo build argument list (for example after 'build') so all Flutter native target builds resolve against the committed lockfile.
- `web/build_web.sh` — Add --locked to the trailing options wasm-pack forwards to cargo build.
- `system-tests/build.sh` — cargo build --locked --package telepathy-cli
- `system-tests/relay/gen-certs.sh` — cargo run --locked --quiet

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
