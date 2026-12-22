# Review findings and recommendations

Items that are not vulnerabilities on their own but that the owner asked to record or that the audit recommends.

# Owner notes given during the audit (must be reflected in the final report)

- [owner, 2026-12-19 ~22:40 UTC] "adding osv dependency scans as a scheduled github actions pipeline should be noted as a review finding"
  -> Final report: review finding / recommendation. Ground it in source: which dependency scanning exists in .github today (checked: see report), and recommend a scheduled workflow (for example google/osv-scanner's action on a cron over rust/Cargo.lock and pubspec.lock, plus the flutter workspace lockfile if present) with fail-on severity and an issue or notification path.
- [parent, 23:35 UTC] An empty untracked file "Writable" was created at 23:07:19 UTC in the primary checkout root by one of the audit's sub-agents (its default working directory is the primary checkout). It was removed at 23:35 UTC; the primary checkout is clean and still on master. Mention in the final report.

## No dependency advisory scanning in CI

Checked on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`: .github/workflows has no osv-scanner, cargo-audit, cargo-deny, Dependabot or Trivy step, and .github/dependabot.yml does not exist. The only scheduled workflow is system-tests-nightly (cron 0 3 * * *). The one-time OSV scan of this audit (827 locked packages) already found four advisories that nothing in CI would have flagged: chrono 0.4.45 unmaintained (RUSTSEC-2026-0543) and serde_json 1.0.154 (RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659; fixed in 1.0.157).

Recommendation: add a scheduled workflow that runs the OSV Scanner over every lockfile and fails on new advisories, for example:

```yaml
name: osv-scanner
on:
  schedule:
    - cron: "0 6 * * *"
  workflow_dispatch:
permissions:
  contents: read
  security-events: write
jobs:
  scan:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: google/osv-scanner/actions/scanner@v9.0.0   # pin to the current release
        with:
          scan-sarif: true
          scan-args: |
            -r rust/Cargo.lock
            -r rust_builder/cargokit/build_tool/pubspec.lock
            -r system-tests/relay/certgen/Cargo.lock
            -r pubspec.lock
            -r system-tests/requirements.txt
      - uses: github/codeql-action/upload-sarif@v3
        if: always()
        with:
          sarif_file: results.sarif
```

The same lockfile set is what the audit scanner read. Pin the action to a released version at adoption time, keep a fail-on severity (medium or above), and decide whether dev-only lockfiles (cargokit build tool, certgen) only report.

## At the audited commit the default toolchain could not compile the integration crate (resolved by PR #143)

Update: pull request #143 (origin/master 511d4667, merged while this audit was running) pins CI to Rust 1.99.1 and raises the recursion limit of the integration test crate. On that commit the crate builds with the workspace default toolchain, and every audit test was re-run there with the same result (see the README section on current master).

Original observation on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`: with the workspace default rustc 1.99.1, CARGO_NET_OFFLINE=true cargo nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --no-run fails with `queries overflow the depth limit` while computing the layout of an async block in runtime/manager/iteration.rs; the same command with cargo +stable (rustc 1.100.1, the version CI uses through actions-rust-lang/setup-rust-toolchain with toolchain: stable) builds in about 3.5 minutes. This is a build-environment problem, not a vulnerability. Recommendation: add a rust-toolchain.toml pinning the toolchain CI uses, or raise the integration crate with `#![recursion_limit = "256"]` so the crate builds on the version developers have as default; every red test of this audit documents the +stable requirement.

## Upgrade the flagged dependencies

Bump serde_json to at least 1.0.157 in rust/Cargo.lock (a `cargo update -p serde_json` once the requirement allows it). The three advisories are reachable only through telepathy-cli, the system-test frontend that a trusted harness drives over stdin, so they are not a product vulnerability today; the upgrade removes the exposure before that parser is reused elsewhere. chrono is unmaintained: it is used only for local timestamps in rust/telepathy-core/src/internal.rs, so plan a move to the maintained fork (chrono-tree or time) at the next dependency pass.

## Web follow-up on 2026-12-21 (owner-authorized use of the deployed app)

The owner asked the audit to answer its open web leads against https://app.telepathy.nexus and deferred the system-test reachability lead. Four facts came out of that session that are not vulnerabilities of their own:

- CI could not see the web call failures: `.github/scripts/smoke_web.py` loads the page, fails only on CSP console text at startup and prints page errors without failing. Resolved on master by pull request #141, which adds browser end-to-end call tests (system-tests/browser) that fail on any uncaught page error.
- The web build has no panic hook, so every Rust panic shows only as `RuntimeError: unreachable`. A diagnostic build with `console_error_panic_hook::set_once()` in a `#[wasm_bindgen(start)]` function printed the exact file and line for all four traps observed; consider shipping one behind the debug build (or forwarding it to tracing-wasm) so web errors are diagnosable from the console.
- flutter_rust_bridge 2.13.0 `rust_async/web.rs:44` panics with `Fail to send output in spawn_local` about 0.8 s after load and again at every session start on the audited build (observed on the local build and on the deployed app). The app keeps working afterwards, but under `panic_abort` each occurrence is a wasm trap in a spawned task; the Dart side drops the handle of a future the Rust side still completes. Worth a look after the CSP finding is fixed.
- The deployed artifact predates the audited commit: its wasm embeds source paths deleted by `e5f717f0` (2026-12-12), and it sends `x-content-type-options` and `referrer-policy` that the committed `web/_headers` lacks. Deployment-side conclusions in this report are therefore stated for the deployed build and for a local build of `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)` separately.

## Incremental pass after pull requests #140, #141, #144 and #145 (2026-12-22)

Master moved from 4b98197d to 21d7caa0. The audit branch was merged with it, every audit test was re-run, every record whose files changed was re-verified by a fresh verifier and a fresh final verifier, and every ledger unit whose files changed was re-read by a hunter with the diff in hand. Facts from that pass that are not vulnerabilities of their own:

- The CSP relaxation in 3bc53112 needs an owner decision. To make browser calls work, `web/_headers` now allows `blob:` and `unsafe-eval` in script-src. The blob grant is required by the worklet loader; the unsafe-eval grant exists only for wasm_thread, whose worker bootstrap calls `js_sys::eval(`self`)`. No attacker-controlled evaluation sink was found (two hunters and two verifiers looked), so the audit records it as hardening, not as a finding: the earlier record was rejected on that ground. The two tests in `test/sec_web_csp_permits_web_audio_runtime_test.dart` that forbid unsafe-eval and the wasm_thread shim stay red on purpose until the owner replaces the thread shim; the fix record in docs/solutions should say so. Every DOM or HTML injection that may be found later is code execution under this policy, so treat any such finding as high.
- The session/3 protocol change did not close the consent-replay findings: SEC-001, SEC-013 and SEC-033 are still red on current master, and the new Withdraw tombstones added a variant (SEC-043: a withdrawn, accepted call revives without a new prompt once four later withdrawals evict its record). The fixes need to clear the accepted-answer registry on call end and on withdrawal, and to check the withdrawn flag in take_matching.
- The browser end-to-end suite added by #141 is now the only check of the web call path. It runs with the Compose discovery stack on the host network and inherits the open system-test leads (SEC-014, SEC-034 has a third site in browser/run.sh, SEC-038). Its own workflow installs unpinned pip packages and an unchecksummed Chromium; hardening notes list the details.
- Two web microphone leads from the new ensure_web_input path need the browser harness and are recorded as needs_validation with exact steps: the microphone stays open when an accepted call exits negotiation early, and a failed web audio construction leaves the track running. The owner can settle both with the system-tests/browser harness in a few minutes.
