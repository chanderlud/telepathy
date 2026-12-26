# Backend audit combined group 1

## Result

- Worktree: `/home/coder/workspaces/telepathy-worktrees/backend-audit-combined`
- Base: `614213e1`
- Final HEAD: `80fabf13`
- Local commits: 23, in the requested group order
- Working tree: clean, apart from the ignored `rust/target` symlink used by Flutter tests
- Patches: `combined/patches-final/`, 23 files
- CodeGraph: synchronized and up to date
- Nothing was pushed

Two follow-up commits fixed merge-only compile errors found during verification. The first restored the capture sample-rate override removed by the API cleanup. The second updated new audio test hosts to the cleaned `AudioHost` trait.

## Commit sequence

```text
4f0e9e34 audio: keep reading when the resampler needs no input, also while muted
28a55ece media: capture every call and room from one plan
ae5cbaf2 audio: report how a processor ended, and end the call when it failed
74db32b7 media: order overlay and statistics by a turn taken before the colle...
75b8271a audio: hand frames over as plain Bytes instead of pooled buffers
babfef00 audio: one scalar implementation of the sample conversions
258bac25 proto(session): SESS-03 one decision for crossed offers and offer-sc...
e2cfc75a proto(session): SESS-09 a typed step for the idle loop
c15d7a84 proto(session): SESS-06 the connection monitor runs inside its session
16c0a174 proto(session): SESS-07 a replacement wait subscribes in the turn th...
331941d0 proto(session): SESS-05 step one, a deferred candidate always gets i...
4ec6bfc9 proto(session): SESS-04 one reader for the control stream
36c6b0e8 proto(session): SESS-06 a session reports its connection only when i...
a252522f refactor: calculate chat frame size directly
06de18e6 fix: abort native Flutter room tasks
960a6bbe refactor: keep one pending display offer
6802a6c0 refactor: remove unused audio APIs
6cffbfe4 test: pin session protocol byte samples
da550d03 test: consolidate integration client builders
a8241d5c fix: release frontend callback lock before awaiting Dart
b0a4f300 fix: look up room member names by peer ID
c8fe2f53 fix: preserve capture sample rate override in audio cleanup
80fabf13 test: align audio hosts with cleaned device trait
```

The AR-01 amendment in `ae5cbaf2` waits for Bob's empty remote hang-up before asserting the exact event. This keeps the assertion from racing the device-failure notification.

## Conflict resolutions

1. `room/registry.rs`, applying `e908c001`
   - Kept session admission tracking through `no_longer_admits`.
   - Kept audio capture-plan lookup and waiting through `active_capture_plan` and `await_capture_plan`.
   - Removed the superseded registry `early_state` and migrated its session test fixture to `capture_plan()`.

2. `session/negotiation/mod.rs`, applying `0b4f7da9`
   - Kept `CallSlotSnapshot` and `PendingDirectCallSlot`.
   - Removed `CallSlotState`, which belonged to the replaced waiting implementation.

3. `telepathy-audio/src/io/input.rs` and `output.rs`, applying `d9f45eed`
   - Kept processor `on_exit` callbacks and accurate detached-thread drop documentation.
   - Removed unused handle controls and their imports.
   - Preserved the input sample-rate override required by capture plans. Clippy later showed that the first resolution had retained the builder method without its field and processing logic. `c8fe2f53` completed the resolution.

4. New audio integration fixtures after the trait cleanup
   - Removed `list_input_devices`, `list_output_devices`, and `output_sample_rate` implementations that were no longer trait members.
   - Moved device descriptors directly into `list_all_devices`. `80fabf13` contains this test-only resolution.

The harness and API patches applied without conflicts.

## Interaction review

### Room admission and capture-plan waits

A room-only idle session stops when `no_longer_admits` observes that neither the active room nor its pending join admits the peer. Earlier negotiation windows also have exit paths. Dropping or revoking pending admission closes the capture watch and cancels completion. `await_capture_plan` then returns `None`, and `await_handshake` rechecks publication or exits. Active-room cancellation wakes an admitted leg. Abandonment sends a goodbye and requests reconciliation. These paths compose without introducing a pending-leg wait that lacks a wake-up.

### Crossed offers and processor failure

The crossing state machine selects one offer to answer before media starts. A processor failure in the resulting call sends the error goodbye, records the expected crossing goodbye, and ends the local call with the device message. The peer handles the remote error through the same call teardown. The review found no second active media controller created by the losing offer. Existing crossed-offer tests and processor-exit tests cover the constituent paths. A dedicated full-stack crossed-call processor-failure test was not added within the time budget.

### Frontend API patches

The callback patch releases the frontend mutex before awaiting Dart, avoiding a lock held across the callback boundary. The room-member patch keys names by peer ID, matching the identity carried by room events. Neither patch required an adjustment to the session or audio resolutions.

## Verification

All build output used isolated target directories under `phase3/combined/`. Complete logs are beside this report.

| Check | Outcome | Log |
| --- | --- | --- |
| `devbox-disk check` | Healthy, 236.1 GiB free at task start | console |
| `cargo fmt --manifest-path rust/Cargo.toml --all` | Passed, no final changes | `combined/fmt.log` |
| `dart format .` | 246 files checked, 0 changed | `combined/dart-format.log` |
| Workspace Clippy, all targets | Passed with 7 audio style warnings and no errors | `combined/clippy-final.log` |
| Main nextest suite | Final run: 489 passed, 2 skipped | `combined/nextest-unit-final.log` |
| CLI integration tests | Included in the final main run, 12 passed. Focused retry also passed | `combined/cli-thread-budget-retry.log` |
| Core library build | Passed | `combined/core-build.log` |
| Flutter analysis | No issues | `combined/flutter-analyze.log` |
| Flutter tests | 581 passed, 2 skipped | `combined/flutter-test.log` |
| Core integration, stress count 3 | Incomplete. First attempt ran 302 tests with 301 passes and 1 timeout. Four-worker attempt stopped after 97 passes and 2 timeouts. Every timed-out test passed its focused replay. | `combined/nextest-core-stress3.log`, `combined/nextest-core-stress3-j4.log` |
| `git diff --check 614213e1..HEAD` | Passed | console |

### Failures and reproductions

- Initial Clippy failed because `AudioInputBuilder::output_sample_rate` referenced its removed field. `c8fe2f53` restored the field, default, denoise interaction, and output-rate selection. The subsequent Clippy run passed.
- The first integration build failed on removed `AudioHost` methods in two new test fixtures. `80fabf13` fixed them. The next build compiled and ran the suite.
- The first main run had 488 passes and one CLI thread-budget failure. The idle CLI reported 6 threads against a limit of 5. The combined focused retry passed. The final full run passed all 489 tests. Base, session, small, and harness reproductions passed. Audio failed once with the same count. This is intermittent evidence rather than a consistent combined-branch regression. A session-prototype build attempt using a shared external target directory mixed audio revisions and was discarded. The direct session binary supplied the passing reproduction used here.
- The first core stress attempt passed 301 of 302 tests in iteration 1. `sess_06_no_status_follows_stopped_on_an_ordinary_restart` timed out at 60 seconds. Its first focused replay failed while opening a scripted stream at 40 seconds. The second combined replay passed in 46.966 seconds. The session prototype's existing binary passed in 47.03 seconds. Base and audio binaries do not contain this test. The final stress run uses four workers to reduce contention with other suites active in the workspace.
- The four-worker stress attempt stopped in iteration 1 after 97 passes and two timeouts. The tests were `another_offer_is_refused_while_the_accepted_call_still_connects` and `parked_connected_callback_does_not_block_end_call`. Both passed together on the combined branch in 2.099 seconds and passed on the session prototype. The three-pass repetition did not complete, so this report does not claim a green stress suite.

## Change size

Against `614213e1`, using `git diff --numstat`:

| Category | Added | Removed | Files |
| --- | ---: | ---: | ---: |
| Production | 2696 | 3003 | 66 |
| Tests | 3108 | 511 | 21 |
| Generated | 0 | 0 | 0 |
| Total | 5804 | 3514 | 87 |

`test/`, paths containing `/tests/`, and `system-tests/` count as tests. `lib/core/rust/` and `frb_generated.rs` count as generated. All other paths count as production, including examples and benchmarks. Embedded `#[cfg(test)]` sections stay in their source file's category, normally production. No binary files changed. The machine-readable count is `combined/diff-counts.txt`.

## Remaining coverage

The Docker Compose system suites and browser end-to-end suites were not run within the 35-minute assembly budget. No mock-application visual launch or screenshots were produced. The three-pass core stress run remains incomplete, and the dedicated crossed-call processor-failure integration test remains a coverage gap.

## Summary

The combined branch contains all requested audio, session, small, harness, and API changes in 23 local commits. Three textual conflict areas were resolved, and two merge-only compile issues were fixed in follow-up commits. The interaction review found compatible room-admission, capture-plan, crossed-offer, and processor-failure teardown paths.

Final formatting, Clippy, main Rust, CLI, library build, Flutter analysis, and Flutter test checks pass. The main suite has 489 passes and Flutter has 581 passes. Two core stress attempts encountered timeouts in three tests under concurrent workspace load. All three passed focused combined-branch replays, and the session prototype passed them as well. The requested three-pass stress run remains incomplete.

Patches, complete logs, CodeGraph status, and line counts are stored under `phase3/combined/`. Nothing was pushed. Docker and browser system suites, visual launch evidence, and a dedicated crossed-call processor-failure test remain outside this run.

## Final verification

The lead auditor repeated the checks after the first report, at `255717ae`. That tree also holds the last five session commits (`1b6e454d` to `e7f3a4ce`).

| Check | Result |
| --- | --- |
| Core integration, retries off, 5 stress iterations without the six long probes | 298 of 298 each time |
| Core integration with the long probes, 3 iterations, nothing else running | 303 of 304, 304 of 304 and 304 of 304 |
| The same 3 iterations on the base | 256 of 256 each time |
| Main suite, retries off | 489 passed, 2 skipped |
| System suite, privileged runner | 120 passed. 67 skipped, of which 64 are the mixed-version tests that need two builds |
| Browser suite in Chrome | 12 of 12 |

The one failure was `room_reconcile_discards_stale_generation_after_teardown`, which races by about a millisecond. It passes 40 of 40 alone on the base and on the session prototype. One of the long probes spins 60 threads and loads the machine for the tests beside it.

Earlier stress runs, made while other agents were building and running system tests, had bursts of failures that hit different tests each time. The unchanged base also had one failure in three iterations under those conditions.

| Further checks at `255717ae` | Result |
| --- | --- |
| `flutter test test` | 581 passed, 2 skipped |
| Real clients, a direct call crossing a room join | 0 of 60 rounds mismatched |
| Real clients, two rooms crossing | 0 of 60 rounds mismatched |
| Real clients, joining an unsaved member | 40 of 40 on the first dial |
| Late statuses after a restart | 0 in 20 restarts |

Counted over the source trees with inline tests left out, the combined tree has 324 fewer production lines of Rust and 8 more of Dart than `614213e1`. The table under "Change size" counts inline tests, benches and examples as production.
