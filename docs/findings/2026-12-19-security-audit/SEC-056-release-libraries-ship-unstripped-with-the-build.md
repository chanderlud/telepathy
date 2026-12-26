# SEC-056 — Release libraries ship unstripped with the build host's cargo home path in every panic location

**Final status (2026-12-22): closed without a change.** Not a vulnerability. The source, the lockfile and the CI home paths are public.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood high: Every published release asset and the deployed web app carry the library, and reading the metadata needs only strings or readelf; no precondition or interaction.; impact low: Disclosure of non-secret internals: the build user's home directory layout, exact dependency versions and internal symbol names that ease reverse engineering; no credential, key or user data is exposed.) |
| Confidence | high: The configuration gap is source-visible on every build path, and the library built with CI's pinned rustc 1.99.1 and Cargokit's command was observed unstripped with 804 home-path strings; symbol retention on Android, Mach-O and wasm was not observed, while the panic-location strings are target-independent rustc behavior. |
| Fingerprint | `release-build-metadata-not-stripped-or-remapped` |
| Review chain | found by Kimi k3.1-pro (h54-final) → reproduced by GLM 5.4 (v77) → final check by Kimi k3.1-pro (f166) |
| Coverage units | `rust%2FCargo.toml%23%5Bprofile.release%5D%20%28opt-level%2C%20lto%20and%20codegen-units%20only%29%20and%20web%2Fbuild_web.sh%20RUSTFLAGS%3A%20no%20strip%2C%20debug%20or%20--remap-path-prefix%20setting :: panic-location%20source%20paths%2C%20toolchain%20and%20registry%20paths%20and%20symbol%20tables%20compiled%20into%20libtelepathy_core%20%28wasm%20and%20native%29%20and%20shipped%20in%20web%2Fpkg%2C%20app-release.apk%2C%20the%20deb%20and%20rpm%2C%20the%20macOS%20app%20and%20the%20Windows%20installer` |

## Where the defect is

**Root cause.** `rust/Cargo.toml` leaves `strip` at Cargo's default `none`, and nothing passes `--remap-path-prefix`: there is no `.cargo/config.toml`, `web/build_web.sh` RUSTFLAGS and Cargokit's Android `CARGO_ENCODED_RUSTFLAGS` carry only target and linker flags, and builder.dart invokes `cargo build --release` with no extra arguments. Panic `Location` strings are live data that even a stripped binary keeps, and no later step strips or inspects the library: Cargokit copies it, `lipo` merges it, CMake `install(FILES ...)` places it, Xcode runs `xcodebuild build` without `DEPLOYMENT_POSTPROCESSING`, and the packaging and release workflows only rename, zip and upload.

**Intended behaviour.** Release compilation of telepathy_core must not ship symbol tables or absolute build-host paths: `[profile.release] strip = true` removes symbol tables on every cargo path including wasm-pack, and every cargo invocation that produces a release library carries `--remap-path-prefix` entries for the cargo and rustup homes, so a release recipient learns nothing about the build machine from the library.

### Trace
- **entrypoint** `.github/workflows/build-flutter.yml` (200) — `flutter build <target> --release` (and `./web/build_web.sh` at line 165) start the release compilation of telepathy_core that the tag artifacts are made from.
- **propagation** `rust/Cargo.toml` (9) — Only opt-level, lto and codegen-units are set; `strip` stays `none` and no rustflag remaps paths.
- **propagation** `web/build_web.sh` (2) — RUSTFLAGS carries target features and linker arguments only, and line 4 builds std from rust-src with `-Z build-std` on nightly, so panic locations keep the cargo and toolchain home paths.
- **propagation** `rust_builder/cargokit/build_tool/lib/src/builder.dart` (151) — `rustup run <toolchain> cargo build ... --release` (line 163) with no extra flags because the crate has no cargokit.yaml; the output directory is returned unchanged.
- **propagation** `rust_builder/cargokit/build_tool/lib/src/build_gradle.dart` (44) — Each Rust dynamic library is copied directly into the Android JNI output directory that the APK packs.
- **propagation** `rust_builder/cargokit/build_tool/lib/src/build_cmake.dart` (35) — Each Rust dynamic library is copied directly into the CMake output directory of the Linux and Windows bundles.
- **propagation** `rust_builder/cargokit/build_tool/lib/src/build_pod.dart` (63) — The static libraries are combined with `lipo` into libtelepathy_core.a, which the Apple Runner executable links in; no strip or remap step runs.
- **propagation** `linux/CMakeLists.txt` (121) — `install(FILES "${bundled_library}" DESTINATION lib)` places the unmodified .so into the bundle that flutter_distributor packages as DEB/RPM and the workflow zips.
- **propagation** `.github/workflows/build-flutter.yml` (215) — flutter_distributor, Inno Setup (lines 219-227), the APK move (229-231) and the macOS bundle (233-244) package the outputs, and lines 266-285 upload them without any metadata check.
- **sink** `.github/workflows/release.yml` (206) — The renamed CI artifacts (line 109) are uploaded as public release assets, and deploy_web (line 241) publishes the web bundle to Cloudflare Pages.

### Evidence
- `rust/Cargo.toml` (9) — The complete release profile is opt-level = 3, lto = true, codegen-units = 1 (lines 9-12); no strip, debug or path-remap setting.
- `web/build_web.sh` (2) — RUSTFLAGS holds target features and -Clink-args only.
- `web/build_web.sh` (4) — wasm-pack builds with `-Z build-std=std,panic_abort`, so std's panic locations come from the build host's rust-src directory.
- `rust_builder/cargokit/build_tool/lib/src/builder.dart` (163) — `--release` is the only profile argument; `extraArgs` is empty because no cargokit.yaml exists.
- `rust_builder/cargokit/build_tool/lib/src/android_environment.dart` (131) — The Android build sets CARGO_ENCODED_RUSTFLAGS (a -L workaround), which overrides any `[build] rustflags` from a cargo config.
- `rust_builder/cargokit/build_tool/lib/src/build_gradle.dart` (44) — File(lib.path).copySync(...) into the JNI output directory.
- `rust_builder/cargokit/build_tool/lib/src/build_cmake.dart` (35) — File(lib.path).copySync(...) into the CMake output directory.
- `rust_builder/cargokit/build_tool/lib/src/build_pod.dart` (63) — performLipo on the static libraries; no strip.
- `linux/CMakeLists.txt` (121) — install(FILES ...) copies the bundled library into the bundle's lib directory.
- `windows/CMakeLists.txt` (85) — install(FILES ...) copies the plugin DLLs into the bundle that windows/installer.iss:41 ships recursively.
- `windows/installer.iss` (41) — Source: ..\build\windows\x64\runner\Release\* with recursesubdirs ships the whole release folder.
- `macos/Runner.xcodeproj/project.pbxproj` (618) — STRIP_INSTALLED_PRODUCT = YES, but the project sets no DEPLOYMENT_POSTPROCESSING, so the `xcodebuild build` at build-flutter.yml:179 never runs the strip phase.
- `.github/workflows/build-flutter.yml` (179) — xcodebuild ... build (not archive) produces the macOS app that becomes the DMG.
- `.github/workflows/build-flutter.yml` (215) — flutter_distributor packages the Linux bundle as DEB and RPM.
- `.github/workflows/release.yml` (109) — Rename and package files: the CI artifacts are moved and zipped into dist/.
- `.github/workflows/release.yml` (206) — Upload assets to GitHub Release with files: dist/*.
- `.github/workflows/release.yml` (241) — Cloudflare Pages deploys web-artifact/telepathy.
- `rust/telepathy-audio/Cargo.toml` (27) — nnnoiseless is a git dependency, so its sources live under ~/.cargo/git/checkouts and a registry-only remap leaves its paths behind (observed in the fix control).
- `rust/.gitignore` (3) — `.cargo/` under rust/ is ignored, so a repository cargo config must live at the repository root.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_release_metadata.rs` (84) — Failing assertion: `[profile.release] in rust/Cargo.toml sets `strip` to None; it must set `strip = true` so release libraries ship without their symbol tables`.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_release_metadata.rs` (126) — Failing assertion: `.cargo/config.toml: no [build] rustflags entry with --remap-path-prefix` and `web/build_web.sh:2: RUSTFLAGS without --remap-path-prefix`.

## Mechanism

Tagged builds compile telepathy_core with `cargo build --release` (Cargokit for Android, Linux, Windows, macOS and iOS; wasm-pack for the web) under a `[profile.release]` that sets only opt-level, lto and codegen-units, and with no path remap on any build path: the repository has no `.cargo/config.toml`, web/build_web.sh sets RUSTFLAGS with target and linker flags only, and Cargokit passes no extra cargo arguments (the crate has no cargokit.yaml). The library is then copied unchanged into every shipped artifact: `File.copySync` into the Android JNI output and the CMake output, `lipo` of the staticlib for Apple, `install(FILES ...)` into the Linux and Windows bundles, then flutter_distributor (DEB/RPM), Inno Setup, the macOS DMG and the APK, uploaded as GitHub Release assets and deployed to Cloudflare Pages. Observed on the x86_64 Linux release library built with CI's pinned rustc 1.99.1 and Cargokit's exact command: `file(1)` reports "not stripped", `.symtab` holds 43,884 local symbols (6,786 of them naming telepathy_core and telepathy_audio internals), and 804 strings embed the build user's home directory through the cargo registry path (`/home/<user>/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/<crate>-<version>/src/<file>`, 115 distinct dependency crates such as tokio-1.54.1); the staticlib that the Apple handoff receives carries 2,711 such strings. On GitHub-hosted runners the same bytes expose `/home/runner`, `/Users/runner` or the Windows runner profile directory. Workspace crates are compiled with relative paths, so the leak is the cargo and toolchain homes, not the checkout directory.

## Reproduction (fails on current master)

- Tests: `sec::sec_release_metadata::sec_release_profile_strips_symbols`, `sec::sec_release_metadata::sec_release_rustflags_remap_build_host_paths`
- Files: `rust/telepathy-core/tests/core_integration_test/sec/sec_release_metadata.rs`, `rust/telepathy-core/tests/core_integration_test/sec/mod.rs`, `rust/telepathy-core/tests/core_integration_test/main.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_release_profile_strips_symbols) | test(sec_release_rustflags_remap_build_host_paths)'
```

- Native interface and input: A release recipient (or a visitor of the deployed web app) who downloads a published asset and inspects the shipped libtelepathy_core with file, readelf and strings; no privilege, peer contact or interaction is required.

- Payload / fixture: `CARGO_NET_OFFLINE=true rustup run 1.99.1 cargo build --release --manifest-path rust/telepathy-core/Cargo.toml -p telepathy_core --target x86_64-unknown-linux-gnu (Cargokit's command from builder.dart:`; `file libtelepathy_core.so`; `readelf -S -W libtelepathy_core.so | grep -E '\.symtab|\.strtab|\.debug'`; `readelf -s -W libtelepathy_core.so | grep -c -E 'telepathy_core|telepathy_audio'`; `strings -n 12 libtelepathy_core.so | grep '\.cargo/registry/src/'`

Observed result: red-run.txt: `[profile.release] in rust/Cargo.toml sets `strip` to None; it must set `strip = true` so release libraries ship without their symbol tables` and `release builds do not remap build-host paths: .cargo/config.toml: no [build] rustflags entry with --remap-path-prefix; panic locations embed the build host's registry and toolchain paths; web/build_web.sh:2: RUSTFLAGS without --remap-path-prefix` with `Summary: 2 tests run: 0 passed, 2 failed, 192 skipped`. Artifact built with rustc 1.99.1: libtelepathy_core.so is `ELF 64-bit LSB shared object ... not stripped`; readelf lists a .symtab with 43,884 local symbols, 6,786 naming telepathy_core/telepathy_audio; strings finds 804 occurrences of ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/<crate>-<version>/src/<file> across 115 dependency crates (for example tokio-1.54.1/src/sync/mpsc/unbounded.rs) and 2,711 in libtelepathy_core.a.

## Conditions

- None: any release recipient or visitor of the deployed web app can read the shipped library; no peer contact, account or user interaction is needed.
- The leaked prefix is the build user's home on the build host: GitHub-hosted runners (/home/runner, /Users/runner, C:\Users\runneradmin) for published releases; the local reproduction exposed the workspace user's home.
- Symbol-table retention was observed on the x86_64 Linux ELF library; the Android ELF, the Mach-O executable linked from the staticlib and the wasm library were not built here, while the panic-location strings are emitted by rustc on every target.
- Panic Location strings are live program data, so a packager that strips symbols still leaves the paths; only --remap-path-prefix removes them.

## Suggested fix

Control the metadata in cargo so every build path inherits it. (1) `strip = true` in `[profile.release]` removes symbol tables from every crate on every target, wasm-pack included (the control build came out `stripped` with no .symtab and 347 dynamic symbols left). (2) `--remap-path-prefix` for the whole cargo and rustup homes, because panic Location strings are live data that strip keeps: a repository-root `.cargo/config.toml` `[build] rustflags` reaches every cargo invocation started without RUSTFLAGS in the environment (Cargokit's Linux, Windows and Apple builds, scripts/build-linux-installers.sh, local builds), while `web/build_web.sh` (RUSTFLAGS) and Cargokit's Android build (CARGO_ENCODED_RUSTFLAGS, which android_environment.dart:188-192 preserves from the Flutter/Gradle environment) override that config and need the same flags. Remap `~/.cargo/` as a whole, since git dependencies live under ~/.cargo/git/checkouts and survived a registry-only remap in the control build. Keep an unstripped copy of each release library privately if release backtraces must be symbolicated, and optionally add a packaging check that fails when readelf/llvm-nm or strings finds a symbol table or `.cargo/` in the shipped library.

Suggested changes:

- `rust/Cargo.toml`:

```rust
[profile.release]
opt-level = 3
lto = true
codegen-units = 1
strip = true

```

- `.cargo/config.toml`:

```rust
# Keep build-host paths out of panic locations in release libraries. The
# prefixes are the GitHub-hosted runner homes; add a local home when building
# distributable artifacts elsewhere. rust/.cargo/ is gitignored, so this file
# must live at the repository root.
[build]
rustflags = [
    "--remap-path-prefix=/home/runner/.cargo/=.cargo/",
    "--remap-path-prefix=/Users/runner/.cargo/=.cargo/",
    "--remap-path-prefix=C:\\Users\\runneradmin\\.cargo\\=.cargo/",
    "--remap-path-prefix=/home/runner/.rustup/toolchains/=.rustup/toolchains/",
]

```

- `web/build_web.sh`:

```rust
export RUSTFLAGS="-Cremap-path-prefix=/home/runner/.cargo/=.cargo/ -Cremap-path-prefix=/home/runner/.rustup/toolchains/=.rustup/toolchains/ -Ctarget-feature=+atomics -Ctarget-feature=+bulk-memory -Ctarget-feature=+simd128 -Clink-args=--shared-memory -Clink-args=--max-memory=1073741824 -Clink-args=--import-memory -Clink-args=--export=__heap_base -Clink-args=--export=__wasm_init_tls -Clink-args=--export=__tls_size -Clink-args=--export=__tls_align -Clink-args=--export=__tls_base"

```

- `.github/workflows/build-flutter.yml`:

```rust
      - name: Build Flutter
        if: matrix.info.target != 'macos' && matrix.info.target != 'ios' && matrix.info.target != 'web' && (matrix.info.target != 'linux' || !startsWith(github.ref, 'refs/tags/'))
        env:
          # Cargokit's Android build sets CARGO_ENCODED_RUSTFLAGS itself and
          # keeps this value (android_environment.dart), so the remap has to
          # travel through the environment, not .cargo/config.toml.
          CARGO_ENCODED_RUSTFLAGS: "-Cremap-path-prefix=/home/runner/.cargo/=.cargo/\u001F-Cremap-path-prefix=C:\\Users\\runneradmin\\.cargo\\=.cargo/\u001F-Cremap-path-prefix=/home/runner/.rustup/toolchains/=.rustup/toolchains/"
        run: flutter build ${{ matrix.info.target }} ${{ startsWith(github.ref, 'refs/tags/') && '--release' || '--debug' }}

```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
