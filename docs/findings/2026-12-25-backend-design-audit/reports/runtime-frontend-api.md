# Runtime checks for frontend-api.md

Base commit 614213e1. Every end-to-end test runs the unmodified production `main()` of the app
against the debug Rust library, with other Telepathy clients in the same process. The clients
connect through the app's default public relays, so a run needs internet access. Only platform
plugins are replaced (secure storage, preferences, window manager, Downloads folder).

## Run

```sh
git apply /home/coder/.quarantine/backend-design-audit/phase3/repro-api/repro-tests.patch
cargo build --manifest-path rust/Cargo.toml -p telepathy_core --lib
./run.sh test/audit/chat_held_test.dart
```

`run.sh` points ALSA at a null device (`null-audio.conf`) and flutter_rust_bridge at
`rust/target/debug`. The bridge can only be initialised once per process, so run one file at a time.

## Files

- `repro-tests.patch`: harness and end-to-end tests. They fail on the base, except the smoke test
  and one of three runs of `chat_free_test`, which depends on timing.
- `ordering-unit-test.patch`: the ordering bug as a Rust unit test, no network.
  `cargo test --manifest-path rust/Cargo.toml -p telepathy_core --lib a_message_reaches_dart`
- `ordering-fix.patch`, `member-names-fix.patch`: fixes, each applied alone on the base.
- `answer-call-prototype-with-ordering-fix.patch`: prototype of the identified prompt with
  `answer_call`, with regenerated bindings. Apply `repro-tests.patch` and then
  `patch test/audit/full_stack.dart full_stack-for-prototype.diff`. Two test fakes
  (audio_settings_test, networking_test) still need the new method.
- `target-signatures.rs` and `target-signatures.generated.dart`: the recommended API as accepted
  by flutter_rust_bridge_codegen 2.13.0 and `cargo check`. Bodies are `todo!()`.
- `logs/`: full output. `base-*` is the untouched base, `base-second-*` a second run,
  `ordering-fix-*` and `member-fix-*` one fix alone, `prototype-*` the prototype.
  `prototype-smoke_test.log` fails on a layout overflow only, because that run lacked the app font.
