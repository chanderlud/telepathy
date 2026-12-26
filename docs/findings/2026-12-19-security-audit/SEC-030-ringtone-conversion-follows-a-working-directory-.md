# SEC-030 — Ringtone conversion follows a working-directory symbolic link

**Final status (2026-12-22): fixed.** The ringtone is kept in application storage. One that would not play is refused when it is chosen or restored. Branch: `security-8-ringtone`. Regression test: `converting_a_ringtone_leaves_the_working_directory_alone` in `rust/telepathy-core/tests/core_integration_test/media/ringtone.rs`, `a_ringtone_too_long_to_play_is_refused_when_it_is_chosen` in `rust/telepathy-core/tests/core_integration_test/media/ringtone.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: It requires a local principal with entry-creation rights in Telepathy's working directory but less write authority than Telepathy, which the repository does not establish for any supported deployment.; impact medium: A successful precondition lets the less-privileged local principal cause Telepathy to truncate and overwrite a victim-owned file with bounded SEA bytes; the attacker does not control the written content beyond the encoded ringtone.) |
| Confidence | high: The full production path was exercised through public load_ringtone, and the current fail-first rerun demonstrated link-following truncation of a controlled victim file in 0.013 seconds. The writer remains unchanged and the reader still uses the same relative path. Only the cross-principal deployment condition remains a precondition rather than an observed fact. |
| Fingerprint | `rust-core-load-ringtone-cwd-symlink-clobber` |
| Review chain | found by Kimi k3.1-pro (v51), GLM 5.4 (h55-final) → reproduced by abliteration large-v2 (v22) → final check by GLM 5.4 (f141) |
| Coverage units | `rust%2Ftelepathy-core%2Fsrc%2Fplayer.rs%23load_ringtone%20File%3A%3Acreate%20of%20ringtone.sea%20relative%20to%20the%20working%20directory :: rust%2Ftelepathy-core%2Fsrc%2Fflutter%2Flogging.rs%23rolling_file_appender%20built%20on%20the%20working%20directory`, `rust%2Ftelepathy-core%2Fsrc%2Fplayer.rs%23load_ringtone%28path%29 :: rust%2Ftelepathy-core%2Fsrc%2Fplayer.rs%23MAX_RINGTONE_WAV_LENGTH` |

## Where the defect is

**Root cause.** load_ringtone writes the encoded result with File::create("ringtone.sea") relative to the process working directory. It validates input extension and sizes, but does not choose an app-owned data directory, use descriptor-relative no-follow creation, or verify the identity and ownership of the final output file, so creation follows a symbolic link placed at that name.

**Intended behaviour.** Selecting a custom ringtone must create or replace only Telepathy's own ringtone file, without following a link or replacement to another file writable by the Telepathy OS principal.

### Trace
- **entrypoint** `lib/screens/settings/sections/audio_settings.dart` (340) — The local user picks a WAV file through the settings UI file picker inside the onPressed handler of the Select custom ringtone file button.
- **propagation** `lib/screens/settings/sections/audio_settings.dart` (350) — The selected path is passed to the Rust ringtone loader through unawaited(loadRingtone(path: path)).
- **propagation** `rust/telepathy-core/src/player.rs` (133) — Rust validates and converts the selected WAV, producing bounded SEA bytes.
- **sink** `rust/telepathy-core/src/player.rs` (164) — File::create truncates or creates the fixed working-directory path and follows a symbolic link. The following write_all writes encoded bytes through the same descriptor.

### Evidence
- `lib/screens/settings/sections/audio_settings.dart` (350) — The conversion is reached by an explicit local ringtone selection.
- `rust/telepathy-core/src/player.rs` (140) — Input metadata is bounded and the reader consumes at most 32 MiB plus one byte. These controls do not protect the output target.
- `rust/telepathy-core/src/player.rs` (161) — The encoded SEA size is bounded before the output file is opened.
- `rust/telepathy-core/src/player.rs` (164) — The output remains a fixed relative File::create path with no link or ownership control, and the file is never flushed.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_ringtone_symlink.rs` (81) — The test asserts that the victim file behind a pre-positioned ringtone.sea symbolic link still contains its sentinel after load_ringtone. The current run failed with left=[] because the link was followed and the victim file truncated.
- `rust/telepathy-core/src/internal/media/audio.rs` (337) — The ringtone consumer constructs the same process-working-directory path and opens ringtone.sea at line 341. No app-specific resolved path passes between writer and reader.

## Mechanism

A local attacker who can create entries in Telepathy's working directory, but cannot directly write a victim user's files, can pre-position ringtone.sea as a symbolic link to a victim-writable target. When the victim selects a valid custom WAV ringtone, File::create follows the fixed relative path and truncates the link target, and the following write_all writes the encoded SEA bytes through that same descriptor using Telepathy's OS authority (tokio completes that write on its blocking pool after load_ringtone returns, since the function never flushes). The code defect and the boundary effect (truncation and then overwrite of the file behind the link) are reproduced locally; the cross-principal deployment condition is a precondition for real-world impact, not for the write-follows-link behavior itself.

## Reproduction (fails on current master)

- Test: `sec_load_ringtone_does_not_follow_working_directory_symlink`
- Files: `rust/telepathy-core/tests/core_integration_test/main.rs`, `rust/telepathy-core/tests/core_integration_test/sec/sec_ringtone_symlink.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_load_ringtone_does_not_follow_working_directory_symlink)'
```

- Native interface and input: A local, less-privileged principal that can create directory entries in the working directory of a Telepathy process running with greater write authority, targeting a file it cannot directly write.

- Payload / fixture: `A symbolic link named ringtone.sea pointing to a victim file containing the sentinel "victim-file-sentinel".`; `A minimal valid 44-byte-header mono 16-bit 16 kHz PCM WAV with 64 zero samples, accepted by the production WAV parser.`

Observed result: FAIL in 0.013 seconds at sec/sec_ringtone_symlink.rs:81: load_ringtone followed ringtone.sea as a symbolic link and truncated victim.txt. The observed victim contents were [] instead of the sentinel. File::create followed the pre-positioned link and truncated the victim file to zero bytes; write_all then uses that same descriptor.

## Conditions

- The victim user selects a valid WAV file as a custom ringtone in the audio settings UI.
- A local principal must be able to create or replace the ringtone.sea entry in Telepathy's working directory while lacking direct write access to the link target, which Telepathy's OS authority can write.
- The process working directory must be writable by that less-privileged local principal; no working-directory ownership or ACL control exists in the repository (the code never sets the working directory), so this is a deployment-specific precondition for victim selection.

## Suggested fix

Write the ringtone into an app-owned data directory chosen by configuration, and create it without following a symbolic link, for example with OpenOptions::new().write(true).create_new(true) on a temporary name followed by a rename over ringtone.sea, or a no-follow create; flush before returning, and make the reader at internal/media/audio.rs resolve the same configured location.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
