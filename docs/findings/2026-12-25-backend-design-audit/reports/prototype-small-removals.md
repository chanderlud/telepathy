# Small backend simplification prototypes

Base: `614213e1`. Seven commits landed. ROOM-04 was tested and rejected without a commit. All work stayed in `/home/coder/workspaces/telepathy-worktrees/backend-audit-proto-small`; nothing was pushed.

## Measured changes

Counts come from each commit's `git diff --numstat`. The measurement script separates production Rust lines from unit/integration tests and test support. Benches and examples are included in test support. Markdown and Cargo configuration are listed separately. Raw numstat and complete file lists are linked for every item.

| Item | Commit and patch | Production removed / added | Tests/support removed / added | Docs/config removed / added | Files | Result and corrections |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| CALL-06 | `d736adfa`, patch | 366 / 181 | 496 / 263 | 0 / 0 | 32 | Landed. Eight variants and slot-only poison errors removed. One lock helper recovers poisoning. The production reduction exceeded the estimate because infallibility propagated through callers. |
| CALL-09 | `69ecc0f1`, patch | 72 / 11 | 8 / 2 | 0 / 0 | 1 | Landed. Direct `u64` size calculation. The real Speedy encoding assertion at the exact limit remains. |
| SESS-05, first step | `6eb4fe7f`, patch | 29 / 7 | 26 / 14 | 0 / 0 | 3 | Landed. `install` is infallible and `Admission::KeptExisting` is gone. No ownership redesign was included. |
| ROOM-04 | Rejected, experiment | Not landed | Not landed | Not landed | 0 | Removing the early query removes the synchronous stale-input error. The experiment was fully reverted. Failure log. |
| ROOM-02, abort only | `c4bbc9fd`, patch | 16 / 14 | 0 / 0 | 0 / 0 | 3 | Landed. Native Flutter now schedules abort. Wasm is a documented no-op. The comment no longer claims abortion proves destructors ran. |
| MEDIA-02 | `8659cb77`, patch | 52 / 53 | 1 / 48 | 0 / 0 | 4 | Landed with generation tagging. The untagged proposal failed its ordering test. One serial forwarder retains the existing parked-callback stall. |
| MEDIA-08 | `b0bf381e`, patch | 19 / 17 | 1 / 14 | 0 / 0 | 2 | Landed. One optional offer with ID-checked removal and one `stop_all`. Net production saving was two lines, below the estimate. The old shutdown passes did not emit duplicate Terminals. |
| AUDIO-08 | `d9f45eed`, patch | 342 / 46 | 83 / 23 | 25 / 3 | 22 | Landed with scope corrections. Partial reads and `SeaResidualSize::from` remain, as explained below. |

Raw measurement output is in measurements.md, and the classifier is in measure.py.

## Item evidence and behavior

### CALL-06

The audit identified the eight variants correctly. Poison recovery is centralized in `CallSlot::lock`; snapshots, transitions, waits, releases, acceptance operations, and wasm microphone accessors are now infallible. This intentionally changes poisoned-lock handling from an error to recovery. A new test poisons the real mutex and reads the state. FRB 2.13.0 regeneration left no generated diff after formatting.

Focused output: core unit tests `252 passed, 2 skipped`; poison test `1 passed, 254 skipped`; end-message integration tests `7 passed, 249 skipped`. Native and default all-target checks passed.

### CALL-09

The direct sum covers the enum tag, text and attachment-count lengths, and per-attachment name/data lengths. The writer-specific overflow test was removed. Five focused tests passed with 249 skipped. No behavior change was found.

### SESS-05

The first step matched the audit. The reusable-candidate test now asserts the installed resolution ID rather than asserting `Some`. Five candidate tests passed with 249 skipped, and the integration target compiled.

### ROOM-04

The audit treated the discarded query result as dead but missed its error side effect. `stale_input_device_returns_room_setup_error_without_call_ended` failed because the join proceeded instead of returning `DeviceNotFound`. The other 11 device-failure tests passed. Four join-race fixtures also depended on the removed query as a hold point; those experiments do not justify changing the public error behavior. No commit or production change was retained.

### ROOM-02

The native behavior change is the requested fix: Flutter's Tokio handle now has `abort()` called on join error or timeout. Wasm keeps the prior no-op semantics. Six join-race tests passed with 250 skipped. Native Flutter and native CLI checks passed.

### MEDIA-02

The untagged shared slot initially passed a weak test through watch coalescing. A callback hold then forced the actual interleaving and failed with posted latencies `[42, 0, 43, 0]` instead of `[42, 43, 0]`; see the log. Generation-tagged publication under one short lock rejects stale writes before they reach the slot. Both reporter tests pass, and all five parked-callback integration tests pass. The implementation adds one production line net and removes the per-call forwarder task. It does not claim to remove cross-call starvation behind a parked callback.

### MEDIA-08

The review's identity requirement is covered inside the existing expiry test: an unknown rejection leaves the live pending offer intact. All 61 native video tests passed with 199 skipped. No wire, FRB, or Dart change was made.

### AUDIO-08

Removed the public config DTO exposure, three `AudioHost` methods, the output-rate builder knob, unused handle controls, `AudioDataSource::try_recv`, the old `BitPacker` methods and storage, four `SeaError` variants, and `test-internals`. Tests and benches use `push_into`/`finish_into`.

The audit was wrong to group the partial-read accumulator with dead API: `AudioInput::read_into` publicly permits partial reads, so removing it would change custom-source behavior. `SeaResidualSize::from` also has five production call sites, not four, and is not dead; its `TryFrom` redesign was excluded. All workspace targets compiled after the removals.

## Full verification

The final autosquashed tree is byte-identical to the tree on which these checks ran.

| Check | Base | Final |
| --- | --- | --- |
| Main suite | `cargo nextest: 476 passed, 2 skipped (10 binaries, 7.279s)` | `cargo nextest: 477 passed, 2 skipped (10 binaries, 7.278s)` |
| Core integration | `cargo nextest: 256 passed (1 binary, 55.933s)` | `cargo nextest: 256 passed (1 binary, 57.169s)` |
| Clippy core | Not run at base | No issues |
| Clippy audio | Not run at base | Completed; seven warnings in unchanged example/test code (`chunks_exact`, type complexity) |
| Clippy CLI | Not run at base | No issues |
| Flutter build | Not run at base | `Finished dev profile ... in 1m 13s` |
| `web/build_web.sh` | Not run at base | `Finished release profile ... in 25.13s`; wasm-opt completed in 29.97s |
| FRB codegen 2.13.0 | Not run at base | No generated diff after required formatting |

The main-suite count differs by two added regression tests and the removed writer-specific overflow test. Core integration remains at the base count. Logs are under proto-small.
