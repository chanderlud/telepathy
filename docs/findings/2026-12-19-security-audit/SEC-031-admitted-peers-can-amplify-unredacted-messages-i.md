# SEC-031 — Admitted peers can amplify unredacted messages into unbounded trace retention

**Final status (2026-12-22): fixed.** Messages are redacted, a session logs only its first ten unexpected ones, and trace files are limited in number and size. Branch: `security-3-content`. Regression test: `a_chat_outside_a_call_is_traced_without_its_content` in `rust/telepathy-core/tests/core_integration_test/session/trace_file.rs`, `an_unexpected_message_from_a_room_member_is_traced_without_its_content` in `rust/telepathy-core/tests/core_integration_test/session/trace_file.rs`, `a_peer_cannot_fill_the_trace_with_unexpected_messages` in `rust/telepathy-core/tests/core_integration_test/session/trace_file.rs`, `a_trace_file_stops_growing_at_its_limit_across_restarts` in `rust/telepathy-core/src/flutter/logging.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood medium: Any admitted peer can trigger the warning without local call acceptance and can repeat it while the session remains live. Exploitation still requires a writable native working directory, and meaningful resource consumption requires sustained messages rather than one small input.; impact low: The demonstrated consequences are local persistent payload retention and 3.4x log amplification, with potential exposure to later local log readers or backups. The bounded test did not demonstrate disk exhaustion, application unavailability, or a new remote disclosure channel, and the privacy policy already discloses payload-bearing diagnostic logs.) |
| Confidence | high: The complete admitted-peer transport, idle warning, default filter, production subscriber, and file sink were checked in the current source at e6b42c33 plus the audit branch. After the scripted peer's ALPN was repaired to telepathy/session/3, the committed fail-first test exercised the real wire protocol and production logger and failed on the asserted omission property in the v52 rerun with the same deterministic payload and session-liveness evidence as before master moved. |
| Fingerprint | `rust-flutter-logging-unbounded-trace-payload-retention` |
| Review chain | found by Kimi k3.1-pro (c13-critic) → also reported by h22-recheck (zai/glm-5.4), final critic recheck wave → reproduced by Kimi k3.1-pro (v15) → final check by Kimi k3.1-pro (f142) |
| Coverage units | `rust%2Ftelepathy-core%2Fsrc%2Fflutter%2Flogging.rs%23rolling%20trace%20file%20%2B%20log%20stream%20to%20Dart :: rust%2Ftelepathy-core%2Fsrc%2Fflutter%2Flogging.rs%23trace%20file%20mode%20and%20payload%20redaction` |

## Where the defect is

**Root cause.** The idle session's unexpected-message warning Debug-formats the whole ProtocolMessage (idle.rs:324) and returns Ok(true) (line 325), allowing repetition; the preceding info line Debug-formats the decoded message too (idle.rs:234). rust_set_up sends those events to a JSON file layer (logging.rs:68-78, attached at 180-190), while rolling_file_appender configures only daily rotation and a filename prefix (logging.rs:54-58), with no size or file-count limit and no pruning elsewhere in the repository. No redaction or event-size control intervenes between the peer message and the persistent writer.

**Intended behaviour.** Unexpected-message diagnostics should record only a stable message variant and bounded scalar metadata, excluding chat text, attachment names and bytes, and ringtones. Persistent tracing should enforce both a per-file size cap and an aggregate retention cap with deterministic pruning so peer traffic cannot grow diagnostic storage without limit.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/session/idle.rs` (233) — The admitted peer's next session message is read at line 233 (read_session_message); a Chat outside call setup reaches the fallback at lines 323-326, which emits session_message_unexpected with ?message and returns Ok(true), preserving the session for further messages.
- **propagation** `rust/telepathy-core/src/flutter/logging.rs` (23) — RELEASE_FILTER is telepathy_core=warn (line 23) and DEBUG_FILTER is telepathy_core=debug (line 22), selected at lines 143-147, so the unexpected-message warning remains enabled without verbose debug logging in release builds, and debug builds also enable the info line.
- **propagation** `rust/telepathy-core/src/flutter/logging.rs` (180) — When the working directory is writable, lines 180-190 attach trace_file_layer (JSON, flatten_event, lines 68-78) over a non-blocking writer for the rolling file. The whole Debug field reaches this layer without redaction.
- **sink** `rust/telepathy-core/src/flutter/logging.rs` (56) — The appender sets only Rotation::DAILY (line 56) and telepathy-trace.log as the prefix (line 57). It configures no per-file size or retained-file bound, and repository-wide inspection found no trace-file pruning path, so payload-bearing events accumulate on local disk.

### Evidence
- `rust/telepathy-core/src/internal/session/connect.rs` (54) — Incoming admission awaits the frontend's get_contact for the authenticated endpoint id (raced against the manager, iteration and peer scopes, lines 50-56); a contact that is none is checked for active-room membership and an unknown peer is closed at lines 64-74.
- `rust/telepathy-core/src/internal/session/idle.rs` (324) — warn!(event = session_message_unexpected, ?message) formats the complete peer message, and line 325 returns Ok(true) so the peer can send another.
- `rust/telepathy-core/src/internal/session/idle.rs` (234) — The same read path first emits info!(event = session_message_received, ?result) with the whole decoded message. The debug-build default filter telepathy_core=debug (logging.rs:22) enables it, which is why the committed test counts two trace lines copying the peer text; the release default drops info level.
- `rust/telepathy-core/src/internal/messages.rs` (59) — ProtocolMessage derives Debug (line 59); its Chat variant contains text and attachments (lines 87-89), and Attachment derives Debug with a name and Vec<u8> data at lines 152-156.
- `rust/telepathy-core/src/flutter/logging.rs` (23) — The release default filter is telepathy_core=warn, making the demonstrated warning part of normal release logging.
- `rust/telepathy-core/src/flutter/logging.rs` (56) — RollingFileAppender::builder sets daily rotation and the trace filename prefix only (lines 54-58); no size or retention option appears here. Unchanged by commit dfd27be6, which only moved the JSON layer into trace_file_layer and added frontend records.
- `rust/telepathy-core/src/flutter/logging.rs` (180) — The production subscriber creates the appender in the process working directory (rolling_file_appender(".")) and attaches the JSON non-blocking file layer at lines 180-190.
- `rust/telepathy-core/src/internal.rs` (80) — SESSION_MAX_FRAME_LENGTH caps an individual control frame at 8 MiB; this does not bound event count, daily file bytes, or retained files.
- `rust/telepathy-core/src/internal.rs` (77) — ALPN is telepathy/session/3 since commit 4f260045; the committed test's scripted peer hardcoded telepathy/session/2 and was refused at the TLS handshake until the repair in 30f18699.
- `PRIVACY.md` (23) — The policy discloses that native diagnostic logs may contain protocol payloads and asks users to redact logs before sharing.
- `PRIVACY.md` (43) — Profile removal explicitly does not delete diagnostic logs, confirming that their lifecycle is independent of in-memory chat and profile deletion.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_trace_payload.rs` (254) — The committed red test sends one real wire-format Chat with 1 KiB of text plus a marker and one 1 KiB dummy attachment over the admitted peer's session stream (tag 5 of the session/3 protocol, which is still Chat).
- `rust/telepathy-core/tests/core_integration_test/sec/sec_trace_payload.rs` (290) — The security assertion requires the persistent trace to omit peer chat text; the current code fails here after the test observes the warning and a still-live session (v52 rerun after the ALPN repair).

## Mechanism

An admitted peer can send a Chat message while no call is active. The idle session logs the entire peer-controlled ProtocolMessage at warn level and continues, and the native subscriber writes that event as JSON to a daily trace file. The appender has no per-file size bound, aggregate retention bound, or repository cleanup path. A bounded real-transport reproduction showed that 2,080 bytes of dummy chat text and attachment data produced a 7,095-byte persistent warning containing the text and every attachment byte, with the session still live. The 8 MiB frame limit bounds only one input, so repeated messages can cause persistent local disk growth and leave peer content available to later log readers, backups, or anyone with whom the user shares logs. PRIVACY.md explicitly warns that diagnostic logs may contain protocol payloads and survive profile removal; the demonstrated security loss is therefore peer-paced amplification and unbounded retention, not a claim that all payload logging violates the stated policy. Nothing in 4b98197d..e6b42c33 touches this path: the idle loop's fallback still Debug-formats the whole message (idle.rs:324) after the info line does the same (idle.rs:234), and rolling_file_appender still sets only daily rotation and a filename prefix (logging.rs:54-58); commit dfd27be6 (pull request #145) only added Flutter errors and warnings to the same trace file. The v52 rerun reproduced the identical evidence: a 7,095-byte session_message_unexpected line for the 2,080-byte payload (3.4x), two lines copying the peer text, every attachment byte copied, session live. The committed test first needed a harness repair: its scripted peer still connected with ALPN telepathy/session/2, which the client has refused at the TLS handshake since the protocol moved to telepathy/session/3 in 4f260045, so the test timed out before its assertion until commit 30f18699 pointed it at the crate's scripted_peer::SESSION_ALPN.

## Reproduction (fails on current master)

- Test: `sec_trace_payload::sec_trace_file_omits_unexpected_peer_chat_payload`
- Files: `rust/telepathy-core/tests/core_integration_test/sec/sec_trace_payload.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_trace_file_omits_unexpected_peer_chat_payload)'
```

- Native interface and input: A fake admitted contact controls one session peer and sends an out-of-call Chat to a fake local client using the real iroh transport and production tracing subscriber.

- Payload / fixture: `ProtocolMessage::Chat with a 1,056-byte dummy text string (a 32-byte marker followed by 1,024 't' bytes) and one attachment named offer.bin containing 1,024 bytes of 0xa5; total peer payload accounted`

Observed result: v52 rerun after the ALPN repair: the test failed at sec_trace_payload.rs:290 with: 'the persistent trace file copied the peer's chat text verbatim: the session_message_unexpected line is 7095 bytes for a 2080-byte peer payload outside any call'. Its evidence line reported that all attachment bytes were copied, that the session remained live, and that two lines copy the peer text: the warn line at idle.rs:324 and the debug-build info line session_message_received at idle.rs:234, which the release default filter drops. This is 3.4x persistent expansion of the dummy payload, identical to the f106 and f15 results; the test stopped at this minimum result and did not attempt disk exhaustion.

## Conditions

- The sender must be an admitted saved contact or active-room member with an authenticated iroh session (connect.rs:54-74); an unknown endpoint is closed before this path.
- The persistent-file effect requires a native build other than Android or wasm and a writable process working directory. The default release filter enables the warning; an operator-supplied filter can disable it.
- The reproduced warning requires Chat to arrive on the idle session outside an active call or negotiation. No local call acceptance is needed.

## Suggested fix

In rust/telepathy-core/src/internal/session/idle.rs:324 and the analogous unexpected-message events, replace whole-message Debug fields with a stable variant label and bounded lengths, never text, attachment contents, or ringtone bytes. The committed test also fails in debug builds on the info-level session_message_received line at idle.rs:234 (?result), so every whole-message Debug field on the session read path, including line 234, must take the same bounded form for that regression test to pass. In rust/telepathy-core/src/flutter/logging.rs:54-58, use a size-bounded rotating writer with explicit per-file and aggregate byte limits, a bounded retained-file count, and pruning during rotation/startup; daily rotation or max_log_files alone does not cap bytes within a file. Keep the committed peer-transport regression test (now on the crate's shared ALPN) and add bounded retention tests for the writer.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
