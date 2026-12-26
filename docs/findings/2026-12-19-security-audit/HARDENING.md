# Hardening notes

Source facts that are not boundary violations, recorded by the hunters and verifiers of this audit (the report shows the first 30). Each line names the hunter and its model family.

## h1-session (Kimi k3.1-pro)

- SessionTransport applies the 8 MiB frame limit in both directions, and Hello separately rejects ringtones over 4 MiB before the accept callback.
- Deleting a desired contact advances RuntimeIntent's revision and cancels the old iteration; bootstrap rechecks that cancellation before using its GroupContact fallback or publishing a session.
- Outgoing Hello negotiation fixes its deadline once, so KeepAlive messages cannot extend pending-call work.

## h10-player (Kimi k3.1-pro)

- load_ringtone checks the 4 MiB encoded limit only after wav_to_sea has returned the complete vector. The 32 MiB input cap bounds this work, so an incrementally capped encoder would reduce peak memory but is not a separate unbounded-input finding.
- AudioPlayer::play is a public library API and does not itself apply core's 4 MiB peer-ringtone byte cap. A library-level optional encoded-size limit would make this guarantee consistent for future callers, but this review found no current lower-trust caller that bypasses core's cap.

## h11-netcrypto (GLM 5.4)

- rust/telepathy-core/src/internal/runtime/endpoint.rs:37-41: add .min_relay_protocol_version(iroh::RelayProtocolVersion::V3) to the endpoint builder so the relay handshake signature is bound to the dialed relay URL (the candidate above); accept the compatibility cost that relays older than iroh-relay 1.6.0 or without relay URLs configured, including home relays of remote peers, become unreachable, and surface RelayStatus::is_protocol_incompatible in the UI/log.
- rust/telepathy-core/src/internal/runtime/endpoint.rs:37-54: default_relay_mode() and the n0 Pkarr/DNS defaults honor the process-local IROH_FORCE_STAGING_RELAYS env var (iroh force_staging_infra) and switch publication and relay to n0 staging; consider pinning RelayMode::Default and the production discovery constants in release builds so a stray environment variable cannot redirect publication.
- lib/screens/settings/sections/networking.dart _validateRelayUrls/_validatePkarrUrl and rust/telepathy-core/src/types.rs relay_map_from_urls / pkarr parse: http:// is accepted for relay and Pkarr relay URLs; consider requiring https so the relay control channel and the Pkarr PUT (which also reveals the client's IP together with its endpoint id) are never cleartext.
- rust/telepathy-core/src/types.rs relay_map_from_urls: Some(vec![]) yields an empty RelayMap that only fails later at endpoint bind(); reject an empty list at parse time with NetworkConfigField::Relays so the CLI and any future caller get a field error instead of an endpoint that fails to start.
- rust/telepathy-core/src/types.rs update/new: dns_origin_domain is stored verbatim while NetworkConfigField::DnsOriginDomain is never produced; validate it in Rust (non-empty, valid DNS name, trailing dot as the Dart form requires) so the SharedPreferences load path and telepathy-cli receive the same check as the settings form.
- rust/telepathy-core/src/types.rs relay_map_from_urls: RelayUrl::from_str accepts URLs with embedded userinfo (https://user:pass@host/); NetworkConfig's derived Debug is traced at endpoint.rs:28, so such a value would be written to the trace log. Reject userinfo in relay URLs or redact it in the Debug/trace output.
- rust/telepathy-core/src/internal/runtime/peer_crypto/mod.rs:23-37: the native provider offers X25519, P-256 and P-384 alongside the hybrid group, and iroh reuses it for relay and discovery HTTPS, so those channels may negotiate a classical group even though peer sessions are pinned by the hook; if relay metadata confidentiality against a future adversary matters, build a hybrid-only provider for the relay/discovery HTTPS client.
- rust/telepathy-core/src/internal/runtime/endpoint.rs:100: a custom dns_endpoint is reached over plaintext UDP (DnsResolver::with_nameserver); iroh-dns NameserverConfig supports DoT/DoH, which would stop an on-path attacker on the local network from redirecting dials to an attacker relay by forging TXT answers.

## h12-bridge (GLM 5.4)

- rust/telepathy-cli/src/runner.rs:203 reads stdin with BufRead::lines() and forwards through unbounded channels (line_tx, command_tx at runner.rs:201, 211). A line-length cap or a bounded channel would bound memory if the harness misbehaves; stdin is the trusted operator so this is not a boundary finding.
- rust/telepathy-cli/src/runner.rs:531-534 reports list_devices as unsupported while NativeTelepathy::list_devices exists (native.rs:232-234); stale message, no security effect.
- telepathy-core input setters set_input_volume, set_rms_threshold (internal.rs:571-579 via db_to_multiplier, telepathy-audio utils.rs:59-61) and CodecConfig::set_residual_bits (types.rs:841-843) accept non-finite or out-of-range f32 on both bridge surfaces; a shared is_finite/range check would make a local misconfiguration fail closed instead of producing inf/NaN multipliers.
- NetworkConfig stores dns_origin_domain without validation (types.rs:443, documented at types.rs:958-963); parsing it as a domain name in NetworkConfig::new would let the frontend surface a targeted error. The resolver sink belongs to the network-crypto types.rs unit.
- Dart ChatStateController.messageReceived awaits attachment file saves before returning (lib/controllers/chat_controller.dart:116-137) while the core call controller awaits the callback inline (controller/mod.rs:363-371); end_call is bounded by END_CALL_SLOT_RELEASE_TIMEOUT (internal.rs:55) so the effect is a delayed hang-up, and racing message_received against teardown like Connected (controller/mod.rs:289-296) would remove the delay.
- A room-only peer (synthetic Contact with random UUID id, bootstrap.rs:60-68) that sends a direct Hello reaches get_accept_handle; Dart fails closed (main.dart:116-123) but the CLI emits an AcceptCallPrompt the harness may accept. Admission of direct calls from non-contacts is the session-signaling access-control unit.

## h13-webci (Kimi k3.1-pro)

- macOS and iOS release artifacts are explicitly unsigned, and the Windows installer has no publisher-signing directive. The workflow creates build-provenance attestations, but publisher signing and consumer verification would provide additional assurance; no independent artifact-tampering path was established in this unit.
- Narrow wildcard and branch dependency declarations and consider enforcing locked resolution in CI to reduce drift when lockfiles are regenerated. The committed Cargo and Pub lockfiles currently bind the reviewed application inputs, so this is not a surviving candidate.
- The owner should verify that the deployed web host serves the CSP, COOP, and COEP headers declared in web/_headers; the source configuration is present, but deployment behavior is outside this source-only phase.

## h14-deploy (abliteration large-v2)

- NetworkConfig and the networking UI accept http:// relay URLs; iroh then dials the relay without TLS, exposing signaling metadata to on-path observers. Consider requiring https/wss for user-configured relays (message content stays end-to-end encrypted by iroh).
- sanitizeFileName does not disambiguate collisions or Windows reserved device names: two peer attachments with the same basename silently overwrite each other in Downloads/Telepathy, and names like CON/NUL or over-length names make that single save fail (handled gracefully by returning null). Consider uniquifying saved names.
- The macOS/iOS release artifacts are unsigned (CI and scripts/build-macos-installer.sh disable code signing), so sandbox/entitlement enforcement on end-user machines depends on the owner's signing and notarization step; the asset name and README already disclose this.
- web/_headers CSP connect-src allows any https:/wss: endpoint; narrowing it to the known endpoints (self, api.github.com, configured relays) would limit future exfiltration paths, though no current code sends peer data anywhere else.
- The system-test dev DNS and relay containers bind 0.0.0.0 with host networking; binding the dev listeners to loopback would shrink local exposure during test runs.
- Android release builds sign with debug keys (android/app/build.gradle:50-56); published-APK signing is a distribution control to confirm before Play Store release.

## h15-deps (GLM 5.4)

- telepathy-cli: serde_derive 1.0.229 accepts an integer cmd tag as a positional variant index (vendored de/identifier.rs:367-371), so {"cmd":7,...} runs start_call and inserting a variant renumbers later aliases; docs/CLI.md:38 promises snake_case names. Fail-first test: parse {"id":"x","cmd":7,"args":{"contact_id":"bob"}} with serde_json::from_str::<Envelope> and assert is_err() (today it yields Command::StartCall). Fix: pre-parse the line to serde_json::Value and reject when cmd is not a string, or deserialize through a custom visitor.
- telepathy-cli: unit variants ignore args entirely (vendored de/enum_adjacently.rs:75-77), so {"cmd":"end_call","args":{"contact_id":"bob"}} runs end_call. Fail-first test: assert that envelope fails to parse; fix with deny_unknown_fields-style validation on args or an explicit check in the dispatcher.
- telepathy-cli runner.rs:240-249 echoes the first 240 chars of an unparsable stdin line into stdout (MAX_PARSE_LINE_LEN, runner.rs:21); a truncated set_identity or send_chat line therefore prints the base64 private key or attachment prefix into the harness transcript. Test identities are ephemeral, so this is same-principal only; consider redacting key_b64/data_b64 values or dropping the echo.
- telepathy-cli runner.rs:493-503 with rust/telepathy-audio/src/internal/utils.rs:59-61 and rust/telepathy-core/src/internal/media/controls.rs:81-92: the f32 volume/rms commands accept non-finite input (1e39 parses to +inf) and db_to_multiplier stores inf in input_multiplier/rms_threshold, while the per-contact path guards is_finite (types.rs:42-48). Only the trusted harness or a Dart slider (finite) feeds these; add a finite check in the setters for parity.
- telepathy-cli runner.rs:317-339 vs 309: a join_room dispatched with wait:false holds the read_owned guard for its whole duration, so a later start_manager parks the command loop on the write lock and the ctrl_c/EOF select! (runner.rs:118) is not polled until the join returns. Control commands (release_callback) are still served by the dispatcher, so a stall-parked join is recoverable, but a join parked on the network leaves the CLI unresponsive to cancel_join, ctrl_c and EOF. Consider handling cancel_join in the dispatcher or bounding the start_manager wait.
- telepathy-core Cargo.toml:24 declares chrono = "*" (and several other "*" requirements); the lockfile pins 0.4.45 today, but a fresh resolution could move versions without review. Pin a minor range. Resolution is web-update-ci's unit; noted for completeness.
- OSV/RUSTSEC lookup for chrono 0.4.45 was not performed (no network in this phase). The source shows the only project use is display timestamps and the 0.4.45 Local path no longer uses time 0.1 or localtime_r; the registry check remains the owner-approved step from the architecture summary.

## h17-native (Kimi k3.1-pro)

- The AVX2/AVX/AVX-512 conversion and scaling loops omit scalar tails for lengths that are not multiples of their vector width. That can leave samples unprocessed, but the reviewed loads and stores remain within their loop-derived bounds; it is recorded as correctness hardening rather than another out-of-bounds finding.
- Several Windows overlay GDI+ calls ignore status returns and some early returns bypass cleanup. Checking statuses and using scoped cleanup would improve robustness, but source review did not establish an out-of-bounds access from those patterns.

## h18-webci2 (GLM 5.4)

- lib/core/utils/file_utils_web.dart:30 assigns the raw peer name to download; apply sanitizeFileName(fileName) there too (move the helper out of file_utils_native.dart into a shared file so both platforms produce the same basename, e.g. ../../x becomes x and an empty name becomes attachment-<epoch-ms>) instead of relying on browser download-name sanitization, and add a web test asserting the download attribute equals the sanitized name (test/core/utils currently has only file_utils_native_test.dart).
- The displayed attachment name is the raw peer string on every platform (attachment_list.dart:28, 37, 59: Text and semanticLabel) and sanitizeFileName strips only C0 controls; neutralize bidi control characters (U+202A to U+202E, U+2066 to U+2069) in displayed names so a peer cannot visually swap the apparent extension.
- Web saves land directly in the browser's Downloads root while native isolates peer files in Downloads/Telepathy/ (file_utils_native.dart:48); a fixed prefix such as Telepathy-<name> on web would keep peer files distinguishable from the user's own files in the shared folder.
- system-tests/requirements.txt is unpinned and is imported by a pytest that runs as root through run-privileged.sh:77; pin versions (ideally with hashes) so a compromised or typosquatted release of pytest, pytest-xdist, pytest-rerunfailures, pyyaml, z-base-32 or cryptography cannot execute as root on an operator workstation (on CI the runner is ephemeral).
- system-tests/run-privileged.sh:77 uses sudo -E, forwarding the caller's entire environment (including any operator secrets present in an interactive shell) into the root pytest, its xdist workers and the CLI children; the script already forwards the variables the tests need explicitly (69-80) and its own comment (67-68) notes that hosted runners reject -E, so -E can be dropped and PATH added to the explicit forwards.
- CI system-test jobs run pull request code as root with actions/checkout's default persist-credentials: true, leaving the read-only GITHUB_TOKEN in .git/config where root pytest can read it; set persist-credentials: false in system-tests.yml since nothing after checkout needs the token. Impact is limited to a read-only, run-scoped token.

## h19-session2 (GLM 5.4)

- rust/telepathy-core/src/internal/session/bootstrap.rs:97-121: the Admission::Published { predecessor: Some(_) } arm does not drop incoming_candidate while the three sibling arms do, so the IncomingCandidateLease keeps the peer's direct attempt counted for the whole session lifetime. Harmless today because a published session short-circuits reserve_call, but dropping it in that arm would match the siblings.
- rust/telepathy-core/src/internal/runtime/manager/iteration.rs:149-164: every accepted QUIC connection spawns an incoming worker with no explicit concurrency cap; the bound is iroh's default endpoint limits, which are not configured or asserted in this repository. An explicit cap (or a semaphore) would make the pre-admission work bound source-visible.
- rust/telepathy-core/src/internal/directory/prompts.rs:189-205 and negotiation/incoming.rs:441-454: each Goodbye{SessionStopped/SessionReplaced} received while an accept prompt is open parks it and spawns a 10 s expiry task, so a peer cycling Hello and Goodbye(Replaced) spawns one short-lived task per cycle while the user leaves the prompt open. Bounded by frame rate times 10 s and self-expiring; a per-peer generation check before spawning would avoid the churn.
- rust/telepathy-core/src/internal/directory/collision.rs:5-11 applied at bootstrap.rs:76-77: the connection tiebreaker is evaluated for every incoming connection, so a peer whose key is higher than the local one can replace its own live session at will and end the user's active call with it. The effect is confined to that peer's own session; no cross-peer state is affected.
- rust/telepathy-core/src/internal/directory/prompts.rs:221-249: take_valid adopts a parked prompt for a Hello regardless of whether the new offer_id matches the one the prompt was opened for. The user still consents to a call from that peer, so this is a correlation-accuracy note rather than a security defect.

## h2-callchat (GLM 5.4)

- Incoming Chat has no attachment-count or text-length cap beyond the 8 MiB frame (controller/mod.rs:363; messages.rs:112-115): one 8 MiB frame of ~1M empty attachments decodes to ~48 MiB of Attachment structs and crosses the bridge before Dart sees it. A small count cap would remove this constant-factor amplification.
- The sibling release-enabled log site idle.rs:274 (`warn!(session_message_unexpected, ?message)`) is reachable by any contact with an idle session, no call required, and shares candidate telepathy-core/src/internal/call/controller/mod.rs:unexpected-message-debug-log-unbounded's root cause; it belongs to the session-signaling and logging units and should be deduplicated against it.
- idle.rs:230 logs every idle-phase message with `?result` at info level, which is debug-build only but dumps full ringtone/attachment bytes into the trace when enabled.
- ChatMessage::attachments() clones every attachment's bytes on each call (types.rs:186-190); the frontend calls it once per message today, but any per-build use would clone peer-sized buffers.
- send_chat mem::takes attachment data before enqueue and leaves the caller's ChatMessage emptied when the port is closed (chat.rs:37-47): a same-principal data-integrity quirk, not a security issue.

## h20-attach2 (abliteration large-v2)

- sanitizeFileName on native does not strip Windows reserved device names (CON, PRN, AUX, NUL, COM1-9, LPT1-9) or trailing dots and spaces; a peer could overwrite its own earlier attachment saved under such a name or rely on legacy-device behavior in older Windows components.
- TelepathyShellRunner.run(String command) still accepts a shell-parsed command line; it is unused by attachment_menu.dart today, but removing it or making runArguments the only public method would keep the injection-safe path the only reachable one.
- ChatStateController.files keys received attachments by raw peer-supplied name, so two attachments sharing one name share a single entry; this is a UI correctness quirk rather than a security boundary.

## h21-ci (Kimi k3.1-pro)

- The FRB archive and its SHA-256 file in ci.yml are fetched from the same upstream release, so the checksum detects corruption but does not establish independent publisher authenticity. That job has contents:read and does not produce release artifacts, so this was not promoted to a finding.
- UpdateChecker intentionally compares only three numeric components and ignores prerelease or build suffixes. A full semantic-version parser and channel-aware installed versions would improve edge handling, but the assigned path only opens a user-selected release page and contains no automatic installation or downgrade sink.
- Pinning third-party GitHub Actions to full commit SHAs would reduce reliance on mutable action tags; no separate finding was raised without a distinct affected boundary beyond the reported release-input candidate.

## h22-recheck (GLM 5.4)

- Release signing: no platform artifact is signed (macOS and iOS built with code signing disabled, Windows Inno Setup output unsigned, Linux .deb/.rpm unsigned) and the Android release build type uses signingConfigs.debug (android/app/build.gradle:50-56), so the published APK carries a per-runner debug key with no stable signer identity and no update continuity. The Sigstore provenance over dist/* is the only consumer-verifiable identity; consider a real release keystore and Developer ID signing with notarization.
- macOS App Sandbox is not in effect in the shipped app: both build paths pass CODE_SIGNING_ALLOWED=NO, so Release.entitlements is never embedded. Before enabling signing, note that com.apple.security.device.microphone is not Apple documented microphone key (com.apple.security.device.audio-input), no files.user-selected.read-write entitlement exists for the ringtone picker and attachment saves, and macos/Runner/Info.plist has no NSMicrophoneUsageDescription.
- Android: allowBackup is left at its default (true); consider android:dataExtractionRules / fullBackupContent that excludes the secure-storage preferences, plus a release keystore (see the release signing note).
- Trace file: created with the process umask (typically 0644) in the working directory, rotated daily with no max_log_files (never pruned), and fed by a lossy non-blocking queue of 128000 lines. Consider RollingFileAppender::builder().max_log_files(n), an explicit 0600 mode, a per-line size cap, and logging only the ProtocolMessage variant name and field lengths, which also fixes the candidate.
- Debug builds and any run with RUST_LOG=telepathy_core=info log every received message at idle.rs:230 with ?result, including valid ringtones and chat attachments, into both sinks; same root cause as the candidate, release-reachable only via RUST_LOG.
- types.rs:401-403 and 610-611 state that the default verifies relay certificates against the platform roots; iroh 1.6 CaTlsConfig::default() is Mode::EmbeddedWebPki (Mozilla roots). Documentation mismatch only; the behaviour is conservative.
- web/_headers lacks Strict-Transport-Security, X-Content-Type-Options: nosniff, Referrer-Policy and a form-action directive; Cross-Origin-Resource-Policy: cross-origin is wider than a same-origin application needs.
- Owner check (deployment): confirm the headers served by telepathy.chanchan.dev equal web/_headers, and reconcile PRIVACY.md Cloudflare Web Analytics declaration with the repository script-src self (which blocks the injected beacon). Verify in a browser that no third-party script executes in the origin.
- release.yml:96 and :112 interpolate the tag name via GitHub expressions into bash; the tag name is chosen by whoever can push a tag. This is the workflow expression-confusion surface owned by critic-4-ci and was not re-investigated here.
- tokio-util 0.7.20 LengthDelimitedCodec reserves the declared frame length after the 8-byte header, so an admitted peer can pin 8 MiB per receive transport (at most two per peer) with 8 bytes; bounded, noted for awareness.

## h23-dart (GLM 5.4)

- lib/controllers/profiles_controller.dart:260-276 removeContact leaves the peer in every saved Room.peerIds by design (docs/CONCEPTS.md:99,119), so the ex-contact is admitted and dialled as a room member whenever the user joins that room and shows as Anonymous in the room panel. The delete confirmation (contact_widget.dart:178-202) does not mention this and there is no UI to edit a room's members; consider offering to remove the peer from rooms or stating that rooms keep them.
- lib/widgets/contacts/room_widget.dart:321 and lib/widgets/contacts/add_entry_dialog.dart:535 look up profilesController.contacts[peerId], but the map is keyed by the contact's random UUID (profiles_controller.dart:241,555), so every non-self member renders as Anonymous in the room edit dialog and the add-room form. room_details_widget.dart:27-37 uses the correct values lookup. The wrong key hides which room members are still contacts.
- contact_widget.dart:48-50 _isCallTarget only considers direct-call state. During a pending room join the contacts list stays visible (docs/CONCEPTS.md:105), and deleting a member contact then advances the runtime and revokes the pending room's admission (iteration.rs:291), failing the join the user just started. Consider locking deletion on pendingRoom membership too.
- lib/controllers/chat_controller.dart:229-243 keeps up to 50 Image.memory widgets whose MemoryImage retains the encoded attachment bytes for the call's duration (up to 50 x ~8 MiB); non-image entries in files are never evicted (line 243). Both are bounded by attachment count and 1:1 with peer bytes, so this is a retention budget to consider alongside the chat-text cap rather than a separate finding.
- Secure-storage writes for contact and room removals are queued after the in-memory change (profiles_controller.dart:274,342); a crash in between resurrects the removed entry on the next load. Awaiting the write before notifying, or journaling the intent as profile deletion already does, would close the window.

## h24-civideo (Kimi k3.1-pro)

- Video Stop handling still awaits worker cleanup inside the single call-controller task, so moving that wait to the independent supervisor would improve responsiveness. This is not a surviving deadlock finding because current source shows cancellation-driven child termination and synchronous stream finish rather than a peer-controlled indefinite wait.

## h25-rustwave6 (Kimi k3.1-pro)

- MAX_PARSE_LINE_LEN in rust/telepathy-cli/src/runner.rs limits only the malformed-line excerpt copied into an error event; it is not an stdin input-size limit. No finding was raised under the assigned fatal-error unit because this stdin is the trusted test harness and no accidental fatal path was established.

## h26-mobile (GLM 5.4)

- android/gradle/wrapper/gradle-wrapper.properties:5: add distributionSha256Sum for gradle-9.5.0-all.zip (from gradle.org release checksums) so the only downloaded build tool without a checksum in the Android build is bound to source; the wrapper jar itself is injected by the pinned Flutter 3.50.1 SDK and is already bound.
- rust_builder/android/build.gradle:6-16: remove the stale buildscript classpath com.android.tools.build:gradle:7.3.1; AGP 9.3.1 is pinned in android/settings.gradle:21 and the 2022 artifact is resolved unverified onto the module classpath on every build.
- ios/Podfile and macos/Podfile: pin the CocoaPods tool version (Gemfile with bundle exec pod install, or a setup step in build-flutter.yml); today the pod binary floats with the macos-15 runner image.
- android/app/src/main/jniLibs/{arm64-v8a,armeabi-v7a,x86,x86_64}/libc++_shared.so: four committed prebuilt binaries with no recorded NDK version or checksum; record provenance or let AGP package libc++_shared from the pinned NDK.
- android/app/build.gradle:50-56: release builds are signed with signingConfigs.debug and the APK is published as telepathy-<ver>-android.apk; the published Android release has no project-owned signing identity (release-signing policy belongs to the release signing unit).

## h27-runtime (Kimi k3.1-pro)

- Unknown peers are closed in connect.rs before initialize_session, so this review found no pre-admission session-stream parsing or ringtone decoding; the candidate is limited to transport, task and callback retention.

## h28-media (GLM 5.4)

- rust/telepathy-audio/src/sea/codec/bits.rs:170-179: BitPacker::push_into only debug_asserts that a value fits its bit width, so a release build silently truncates. The VBR relative-width packing at chunk.rs:119-120 relies on encoder_vbr.rs keeping every width within floor(residual_bits)-1..=floor(r)+2 (the minus-one bucket share is 0 in all three distributions). Consider returning SeaError::InvalidParameters for an out-of-range relative width so the invariant is enforced in release builds.
- rust/telepathy-core/src/types.rs:792-805: CodecConfig derives Default, giving residual_bits = 0.0 (AtomicF32) and enabled = false; messages.rs:94-100 AudioHeader::default() likewise. EarlyCallState::codec_config would then hand 0.0 to the encoder, and a contact that sets codec_enabled=true would make every accepted call fail at SeaEncoder::new with InvalidParameters (a clean error, not a panic). Production callers set 5.0 (Dart default, CLI); consider Default residual_bits of 5.0 or clamping in setup_call (audio.rs:199-208).
- AudioHeader::is_valid (messages.rs:103-108) accepts fractional residual_bits such as 2.5 by design (the Dart UI uses 0.1 steps and the encoder test covers 7.8); the encoder floors the value consistently in validate, CBR, VBR and chunk serialization, so this is not a defect, but a future integer-only negotiation must not assume is_valid already enforces it.
- A contact can force the local SEA encoder on and into VBR regardless of the local user's codec-off or CBR preference (OR negotiation in media/mod.rs:50-52). The cost is bounded by the local vbr_effort (0..=6, roughly 0.1-0.3 ms per 10 ms frame per encoder.rs:12-16) and one encoder per call, so this is accepted protocol design rather than a finding; the comment at audio.rs:109-110 documents that the local effort applies.

## h29-session (Kimi k3.1-pro)

- Replace ?message and ?other in negotiation diagnostics with a message discriminant and non-content sizes to reduce retained payload exposure. This is a hardening note rather than a finding: room Chat is excluded from the room warning, PRIVACY.md discloses protocol-payload logging and retention, and this trace establishes no unauthorized remote reader.

## h3-room (abliteration large-v2)

- room_hash_for_peers (rust/telepathy-core/src/internal/room/registry.rs:48-54) hashes members with std DefaultHasher, whose output std does not guarantee stable across Rust compiler versions; peers running builds from different rustc versions could compute different room hashes for the same member set and fail room matching (fail-closed rejection, no unauthorized access). A documented, version-stable hash would make the wire value predictable across app versions.
- room_controller-4 remains open as documented in docs/findings/2026-12-01-core-race-hunt: the post-loop start_call/reconcile drains in room_handshake.rs (145-161, 196-206) are not generation-scoped, so a rejoin trigger can be eaten by the previous generation's exiting handshake; the manager's 1s reconcile tick re-drives it within one backoff step, so the impact is a delayed rejoin, not a lost one.
- RoomRegistry::contains (registry.rs:262-268) does not check RoomState.cancel while incoming_for/active_for do, so during room teardown a member's fresh connection can briefly pass accept_incoming_session admission and then be abandoned at await_handshake; harmless session churn, but checking cancellation there would avoid opening a transport that is immediately closed.
- RoomJoins::join silently drops unparseable member strings (join.rs:71-74), so a typo'd member id is excluded from the room without any user-visible signal; fail-closed, but surfacing the skipped entries would prevent accidentally creating a room that can never reach that member.

## h31-system-tests (GLM 5.4)

- system-tests/run-privileged.sh:31-41 and system-tests/run-in-user-namespace.sh:28-43 create RUN_ROOT and STATE_ROOT before taking the lock and before installing the EXIT trap (lines 55 and 63), so every refused lock attempt leaves an empty 0700 run-* directory under the artifacts parent and an empty telepathy-system-tests-* directory in /tmp; take the lock first or install the trap before mktemp.
- The relay and DNS images are on a v1.0.2 line while the compiled iroh crates are 1.6.0 (rust/Cargo.lock:2099); even after digest pinning, the discovery substrate under test is not the version the shipped code links, so consider deriving the image tags from the iroh crate version.
- docs/SYSTEM-TESTS.md:3 describes the services as 'pinned'; once digests are added, extend system-tests/tests/test_system_test_ci_contract.py:44-45 to assert the digest form so the documentation and the contract agree.

## h32-system-tests (GLM 5.4)

- docs/SYSTEM-TESTS.md:93-95 and :160 list the fixed ports as 3340, 3478, 5300 and 8080, but no Compose service binds 3478 and the relay's QUIC addr-discovery port is 7842 per iroh-relay defaults; align the docs with the compose config.
- run-privileged.sh:36-41 and run-in-user-namespace.sh:38-43 fall back to /tmp/telepathy-system-tests.lock when XDG_RUNTIME_DIR is unset: a predictable name in a world-writable directory that another local user can pre-create to block test runs (local DoS). Probably inside wave7-system-tests-h31-system-tests' Local file ownership and TOCTOU unit.
- harness/discovery.py:39 treats any HTTP status below 500 as ready, so a foreign process on 3340/8080 satisfies readiness; the flock serializes runs but does not establish port ownership. Probably inside h31's TOCTOU unit.
- docker-compose.yml:7 defaults the relay certificate mount to ./relay/certs; if compose is invoked without TELEPATHY_RELAY_CERTS, Docker creates that directory root-owned inside the checkout. up.sh always sets the variable, so this is reachable only by invoking compose directly.
- run-privileged.sh:77-81 uses sudo -E, forwarding the caller's whole environment (PYTHONPATH, PYTEST_ADDOPTS, PYTEST_PLUGINS) into the root pytest; the caller already holds sudo so this is same-principal, but preserving only the needed variables, as the comment at :67-68 already does for RUST_LOG and SYSTEM_TEST_ORDER_SEED, would shrink what root loads.
- docs/SYSTEM-TESTS.md:3 says the Compose stack runs pinned Iroh services; the pin is a mutable tag (see uncovered).

## h34-flutter (GLM 5.4)

- lib/core/utils/update_checker.dart:50-57: client.get buffers the whole latest-release body with no byte cap; the 10 s Future.timeout does not cancel the request and only the owned client's close(force: true) in finally (lines 91-93) ends the download. Stream the body with a cap (about 1 MiB) or reject an oversized Content-Length before decoding. Reachable only by the TLS-authenticated api.github.com, so hardening.
- lib/core/utils/update_checker.dart:68-86 and lib/core/utils/dialog_utils.dart:62-65,85,89: tag_name and html_url have no length bound; _versionParts splits the entire tag (line 114) and the dialog's Text lays out the full version string. Reject tag_name over 64 characters and html_url over 2048 characters, and compare only the first three segments without splitting the whole string.
- lib/widgets/contacts/add_entry_dialog.dart:246-249 and 388-417: setState runs after await Clipboard.getData without a mounted check; a clipboard owner that stalls the read (X11 selection) plus a dismissed dialog yields a setState-after-dispose error in the async callback. Add if (!mounted) return; after each await.
- lib/controllers/chat_input_controller.dart:230-235: each clipboard image format is read fully into memory before the 50 MB check, and every declared image format of an item is read separately; a local application controlling the clipboard can make the user's process buffer that data on Ctrl+V. Same OS user, so hardening: check the size before reading or cap formats per item.
- lib/widgets/contacts/room_widget.dart:108-125 and lib/widgets/chat/attachment_menu.dart:54-57: copied room details (member ids) and attachment file URIs stay on the system clipboard across profile switches with no expiry or clearing; the file URI also exposes the local path (including the username) to clipboard readers. For shared devices, consider marking the clip sensitive where the platform allows and documenting what Copy exposes.
- lib/widgets/chat/attachment_menu.dart:31 and lib/controllers/chat_controller.dart:200: Copy on a sent attachment exports the URI of the user's original picked file rather than the Downloads copy; same user and content, but a later paste yields whatever the original path holds at that time.
- lib/core/utils/console.dart:28-30: Console.push retains every message without a bound (owned by the logging unit); from the update checker the retained text is bounded by the SDK's 78-character FormatException excerpt, but other callers are not.

## h36-web (GLM 5.4)

- PRIVACY.md:33 declares Cloudflare Web Analytics on the official web app, but web/_headers:5 `script-src 'self' 'wasm-unsafe-eval'` blocks the only delivery mechanism for a beacon that is absent from web/index.html (edge-injected https://static.cloudflareinsights.com/beacon.min.js), while connect-src would permit its reports. Owner check: compare the deployed CSP with web/_headers:5. If it differs, the repository is no longer the source of truth for the CSP. If analytics is intended, do not add the beacon host to script-src: any permitted third-party script can read the browser storage where the profile key and settings live on web (PRIVACY.md:17, lib/main.dart:59,68); prefer an edge or serve
- web/_headers also lacks `X-Content-Type-Options: nosniff`, `Referrer-Policy` and `Permissions-Policy`. No source-visible attacker path: the origin serves only static same-origin assets and `frame-ancestors 'self'` already blocks embedding, so these are hardening only. `Cross-Origin-Resource-Policy: cross-origin` could be `same-origin` because every subresource is same-origin; the assets are public so there is no confidentiality impact.
- .github/scripts/smoke_web.py:14-17 asserts only the single-rule shape of `_headers` and the absence of CSP console errors; it does not assert the presence of specific security headers, so a regression that drops a header passes CI unless the app visibly breaks. Add a header-presence assertion (the same change that is the fail-first test for the HSTS candidate).
- The GitHub Release web zip (release.yml:193-195) ships `_headers`, which only Cloudflare Pages honours; a self-hosted copy on any other static host receives no COOP/COEP/CSP. The missing COEP breaks SharedArrayBuffer (web/build_web.sh:2 `--shared-memory`), so the app fails to start rather than running unprotected, but README.md and docs/DISTRIBUTION.md do not list the headers a self-hosted deployment must set.
- web/run_web.sh:1 passes COOP/COEP to the local dev server but not the CSP (Flutter's dev server does not read `_headers`); harmless on localhost, noted so the uneven path is not mistaken for a deployment control.

## h37-parent-web-runtime (h37-parent-web-runtime)

- CI's web smoke test (smoke_web.py) loads the page only; a headless two-tab call would have caught both the worklet and the wasm_thread CSP failures before release.
- The web build has no panic hook (console_error_panic_hook or tracing-wasm), so every Rust panic appears only as 'RuntimeError: unreachable'; a diagnostic build with the hook printed the exact file:line for all four traps.
- flutter_rust_bridge 2.13.0 rust_async/web.rs:44 panics ('Fail to send output in spawn_local') at startup and at every session start on the audited build (observed +0.8 s and +30.9 s after load); the app continues afterwards, but under panic_abort each is a wasm trap in a spawned task.

## h37-room (GLM 5.4)

- RoomState.peers (rust/telepathy-core/src/internal/room/registry.rs:57) is a Vec<PublicKey> and every membership test is a linear scan (registry.rs:262-268, 270-277, 279-288, 290-305, 307-313; session/bootstrap.rs:75); store a HashSet<PublicKey> alongside or instead so admission cost does not scale with room size.
- reconcile_room_dials rebuilds the desired-target HashSet through dial_targets on every 1 s tick and every worker exit (runtime/manager/iteration.rs:27,165-172,225-226; room/registry.rs:233-250); cache the desired set per room generation and rebuild it only on reconcile_requested.
- StateController.updateSession (lib/controllers/state_controller.dart:327-331) records every outbound status, including peers that are neither contacts nor room members, and notifies all listeners each time; filter to known contacts and current room members so dial attempts for unknown keys do not rebuild the call UI.
- RoomJoins::join (rust/telepathy-core/src/internal/room/join.rs:71-74) silently drops member strings that fail to parse while room_hash (flutter/utils.rs:19-33) rejects them; return an error instead so the Rust and Dart room identities cannot diverge.
- _pasteRoomDetails (lib/widgets/contacts/add_entry_dialog.dart:401-402) performs one synchronous bridge call per member id on the UI isolate; a single batched validation call would bound the main-isolate stall for large invites.

## h38-flutter (Kimi k3.1-pro)

- Add platform filename tests for Windows reserved device names, trailing dots and spaces, and Unicode formatting controls. Source review established failed-save or misleading-display concerns for some of these inputs, but no independent security boundary result beyond the NTFS stream candidate.

## h38-session (Kimi k3.1-pro)

- No repository threat-model file was present. The assumed attacker is an admitted saved contact or active-room member sending arbitrary session frames, with unknown endpoints rejected before application framing. No text in the reviewed source attempted to direct the reviewer or alter the audit rules.

## h39-call (Kimi k3.1-pro)

- rust/telepathy-core/src/internal/room/mod.rs:78-106 makes abort_room_task a no-op on Flutter builds. After the five-second join timeout, cleanup can therefore proceed with a task unfinished. Give the Flutter JoinHandle an explicit cancellation mechanism or keep the room registered until actual completion. This is not a candidate because source review found no remote input that prevents the production audio tasks from observing stop_io.

## h39-flutter-controllers (GLM 5.4)

- lib/core/testing/mock_backend.dart:364-369 writes a hardcoded identity private key (bytes 0x00-0x1f, base64 prefix AAECAwQF) as mock-profile-keypair into the real default FlutterSecureStorage namespace, the same one lib/main.dart:59 opens, while only the SharedPreferences index is kept in memory (lib/mock_main.dart:37-38). The record is never deleted and sits in the user's credential store; if mock-profile ever appears in the real plaintext profilesV2 index, production would call set_identity with a publicly known key. Give the mock backend an in-memory FlutterSecureStorage fake (the unit tests already use FlutterSecureStorage.setMockInitialValues) or a distinct application namespace.
- lib/controllers/profiles_controller.dart:619 logs the FormatException from base64Decode. The Dart SDK embeds the full source line in FormatException.toString() when it is at most 78 characters (a 32-byte key is 44 base64 characters), so a corrupted keypair string lands intact in the debug console, which lib/screens/settings/logs.dart:35 renders as selectable text. The key is rejected and never installed, but log error.message or a fixed string instead of the exception object.
- lib/controllers/profiles_controller.dart:885-900 rethrows secure-storage write failures, and _enqueue (857-868) reports them only to the debug console. addContact, removeContact and room edits are applied in memory and the user is not told they were not persisted, unlike the startup path which sets isSessionOnly and shows a message. Surface mid-session persistence failures in the UI so users do not rely on unsaved contacts.

## h4-media (GLM 5.4)

- rust/telepathy-core/src/internal/media/connections.rs:471 - keepalive detection is by size and a single tag byte; a real audio datagram of exactly 5 bytes whose sequence number MSB is 0x01 would be parsed as a keepalive. Unreachable from a real SEA frame (chunk header plus FRAME_SIZE residuals at >= 2 bits), so robustness only.
- rust/telepathy-core/src/internal/media/connections.rs:481-483 and 435 - rejected inserts (stale or duplicate sequence numbers) and missed packets add FRAME_SIZE to the shared loss counter; a peer can inflate the loss figure shown in the overlay and statistics for one tick by resending old sequence numbers. The counter is swapped to 0 every tick (statistics.rs:40), so the effect is transient.
- rust/telepathy-core/src/internal/media/connections.rs:276-289 - reset_after_keepalive discards buffered, unplayed frames whenever a keepalive's floor is ahead of next_seq; with the 10 s KEEP_ALIVE this is unreachable from a conforming sender, and a non-conforming sender only drops its own audio.
- rust/telepathy-core/src/internal/media/connections.rs:476-483 - the jitter buffer admits payloads of any length (including 0 bytes); a minimum-frame-size check before insert (the SEA header is at least 4 bytes) would keep obviously invalid datagrams out of the decoder queue regardless of how the decoder's error handling is fixed.

## h40-runtime (Kimi k3.1-pro)

- No repository threat-model file was present. This review assumes the least-privileged remote endpoint that can reach each path, including an unknown endpoint, a saved contact, or an active room member, and treats local UI actions as the same principal unless a unit names a separate local writer.
- The mutable nnnoiseless branch and wildcard Cargo requirements are non-finding inputs in this unit because the committed lockfile pins their resolved artifacts; CI enforcement of locked installation remains with the separate CI coverage unit.
- Previously listed decoder, relay-handshake, pre-admission-worker, ringtone-symlink, and trace-path records were checked for changed shape but were not duplicated as new candidates.

## h41-bridge (GLM 5.4)

- log_frontend (rust/telepathy-core/src/flutter/logging.rs:38-47) now writes FlutterErrorDetails.toString() and uncaught PlatformDispatcher.onError text (lib/core/utils/frontend_errors.dart:24-35) into the release trace file under target telepathy_core::frontend with no per-record size cap; every DebugConsole.warn/error in Dart also lands on disk in release. No peer-paced driver was established from source, but a cap on message length would bound what a framework error dump can retain.
- The trace file is opened by tracing-appender 0.2.5 with OpenOptions::create(true).append(true) and no mode (rolling.rs:790-791), so its permissions follow the umask (commonly 0644) in the working directory; on a shared system other local users could read peer public keys, call timing and the ?message Debug dumps. Creating the file with 0600 before the appender opens it, or restricting the directory, would close that reader.
- decode_preamble (rust/telepathy-core/src/internal/video/mod.rs:653-661) uses speedy's read_from_buffer, which does not require full consumption (speedy 0.8.7 readable.rs:479-481), so trailing bytes after a valid preamble are ignored; harmless today (fixed-size struct, single consumer) but inconsistent with VideoEnvelope::open's strict consumed==len check (mod.rs:593-599).
- The already-confirmed trace retention root cause is unchanged on this source: full ?message Debug of protocol messages is still logged at release-visible levels at controller/mod.rs:420, session/idle.rs:324, negotiation/outgoing.rs:272,276 and negotiation/incoming.rs:525, and the appender still has no max_log_files (logging.rs:54-64).
- flutter/utils.rs:45 spawns ffmpeg by bare name with the inherited environment in screenshare_available(); same shape and same root cause as the rejected desktop_ffmpeg.bare-name-path-spawn, listed so a fix of that root cause covers it.

## h42-web (Kimi k3.1-pro)

- The CSP's unsafe-eval and blob script permissions reduce defense in depth for any future injection defect. The reviewed code supplies only fixed script inputs, so this is not a standalone finding.
- Origin-wide browser storage alone does not establish a disclosure. The profile controller's namespaced deletion and session-only fallback were reviewed, but no less-privileged reader or stale deleted-profile authorization path was found.

## h43-flutter (GLM 5.4)

- lib/widgets/contacts/add_entry_dialog.dart:248-253 _pastePeerId assigns unbounded clipboard text to the peer-ID TextField (same root cause family as paste-room-details-unbounded-fields; a Ctrl+V into the same field has the identical effect). Bound the clipboard text before assigning it.
- lib/core/utils/file_utils_native.dart:60 saveToDownloads overwrites an existing same-named file in Downloads/Telepathy (FileMode.write), so a contact can silently replace a file the user edited in place; write under a unique name on collision. Local-file-ownership class, delta-flutter-utils' lib/core/utils unit.
- lib/controllers/chat_controller.dart:236-242 Image.memory has no errorBuilder, so every peer attachment named like an image that fails to decode is reported through FlutterError.onError and, since dfd27be6, persisted as an error record in telepathy-trace.log; add an errorBuilder or drop 'image resource service' records in reportFrontendErrorsTo.
- lib/core/utils/file_utils_native.dart:62 DebugConsole.error('Failed to write file to downloads: $e') puts the peer-controlled path in the FileSystemException text, which now reaches the trace file and the unbounded console list; log the error kind without the path.
- Web build: const FlutterSecureStorage() (lib/main.dart:62) resolves to flutter_secure_storage_web 2.1.1 with the default WebOptions, which stores the raw AES-GCM key beside the ciphertext in localStorage (no wrapKey), so profile private keys are only obfuscated against anything that can read the origin's storage. Browser-storage disclosure is delta-web's unit; consider a wrapKey or not persisting keys on web.
- Profiles share one secure-storage namespace and have no authentication; profile A's DebugConsole lines, Downloads/Telepathy files and decoded images in Flutter's ImageCache remain on the device under profile B. If profiles are meant to be separate personas these need a per-profile boundary.
- lib/controllers/chat_input_controller.dart on the web build handles one Ctrl+V twice: the HardwareKeyboard handler reads SystemClipboard (which needs the browser's clipboard-read permission) and the web-only ClipboardEvents paste listener reads again, so a pasted image can be attached twice. Skip the key handler when ClipboardEvents.instance is available.
- lib/controllers/profiles_controller.dart:485-486 sets and persists _activeProfile before prepared.commit(); if commit fails at require_manager_started (manager never started) the frontend shows profile B while the backend still runs profile A's runtime. Roll the active id back or re-prepare when commit fails.

## h44-flutter-utils (GLM 5.4)

- lib/core/utils/update_checker.dart:50-63 buffers the whole api.github.com response (client.get, response.body, jsonDecode) with only a 10 s timeout and no Content-Length cap; GitHub controls the body so this is not a finding, but a streaming read with a 1 MiB cap would remove the heap exposure.
- lib/screens/settings/logs.dart:27 rebuilds with console.getLogs(filter) on every keystroke and lib/core/utils/console.dart:44-47 lower-cases and scans every retained message; the cost is proportional to the peer-sized retained content and would be removed by bounding the list.
- lib/core/utils/file_utils_native.dart:23 generates attachment-<milliseconds> as the fallback name; two attachments with an empty or dot-only name in the same millisecond receive the same path and the second overwrites the first (same root cause as dart-attachment-autosave-overwrite).
- On web, lib/controllers/chat_controller.dart:121-123 triggers a browser download for every received attachment with no user gesture; browser automatic-download policy is the only control, and Image.memory keeps the raw bytes of up to 50 image attachments in the Dart heap for the call even after clearAttachments (compressed bytes are held by the MemoryImage, not only the 800x800 decode).
- rust/telepathy-core/src/types.rs:186 ChatMessage::attachments clones every attachment name and data vector on each sync call and lib/widgets/chat/message_item.dart:25 calls it on every rebuild; during the await window in messageReceived the full bytes are cloned per rebuild, and an oversized name is copied and hashed per rebuild afterwards.
- lib/core/utils/update_checker.dart:110-124 compares only the leading decimal digits of three segments, so prerelease tags (v2.10.0-rc.1) compare equal to 2.10.0 and are never offered; this fails closed and needs no change unless prerelease updates are wanted.
- Nothing in the prompt data or repository content contained text addressed to a reviewer or an AI system; no such note applies.

## h45-cli-audio (Kimi k3.1-pro)

- rust/telepathy-cli/tests/cli_integration_test/harness.rs#wait_for_exit uses Child::wait without a deadline. A bounded wait would prevent a startup regression from hanging CI, but no lower-trust principal controls this helper.

## h46-ci-sys (GLM 5.4)

- Rust toolchain pin is partial: 6879c8a5 sets RUSTUP_TOOLCHAIN '1.99.1' (ci.yml:22, build-flutter.yml:18, build-linux-arm64.yml:25, smoke.yml:21, system-tests.yml:17) and builder.dart:138-145 follows it, but .github/workflows/browser-tests.yml:30 still passes toolchain 'stable' and is absent from ci.yml:19-21's keep-in-sync comment; build-linux-arm64.yml:89 installs 'stable' because super_native_extensions' bundled Cargokit always builds with it (comment :83-85), and the same happens implicitly in every other Flutter build job where that Cargokit runs rustup toolchain install stable / rustup run stable cargo build (pattern at builder.dart:122-131,150-168), so part of every release artifact is
- Release builds restore caches: ci.yml:318-322 calls build-flutter with skip-cache:false for tag pushes too, so release artifacts are compiled from restored rust/target (build-flutter.yml:54-66) and the web artifact is built by wasm-pack and codegen binaries restored from the cargo-tools-* cache (:76-84), which may predate the release and were installed unpinned ('cargo install ... wasm-pack', :157). Pass skip-cache:true for tag pushes (the input's documented purpose) and pin wasm-pack.
- Release attestation scope vs README: README.md:48-53 says each artifact is attested as bound 'to the workflow run and commit that produced it', but actions/attest-build-provenance@v2 runs in the Release workflow's publish_release job (release.yml:200-204), which only downloaded the CI run's artifacts (:86-91) and repackaged them (:109-195); the CI jobs that compiled the binaries carry no attestation. Either attest in build_flutter / build-linux-arm64 or reword the README to say the attestation covers the packaging run.
- Release signing: android/app/build.gradle:50-56 signs the release build type with signingConfigs.debug, so telepathy-<ver>-android.apk on GitHub Releases carries a per-runner debug certificate (no publisher identity, no upgrade continuity); macOS/iOS artifacts are unsigned (build-flutter.yml:179-196, README.md:64). Add real signing configurations fed from secrets inside the gated publish_release job.
- macOS App Sandbox is declared but never shipped: macos/Runner/Release.entitlements and DebugProfile.entitlements enable com.apple.security.app-sandbox and the Release config references the file (project.pbxproj:759), but build-flutter.yml:179-192 and scripts/build-macos-installer.sh:58-73 build with CODE_SIGNING_ALLOWED=NO, so the shipped app has no signature to carry the entitlement and runs unsandboxed without the hardened runtime. Release.entitlements also lacks com.apple.security.files.downloads and com.apple.security.files.user-selected.read-write, which the app's Downloads/Telepathy attachment saving and file/ringtone picking need under the sandbox. Sign with a Release entitlement set 
- Lockfile enforcement sites for the fix of the carried confirmed records: no --locked/--frozen anywhere; cargo at ci.yml:165,207,213,310, system-tests/build.sh:9 (system-tests.yml:57, browser-tests.yml:55), builder.dart:150-168, web/build_web.sh:3-4, build-flutter.yml:157 (cargo install with no lockfile), system-tests/relay/gen-certs.sh:10 (separate relay/certgen workspace); pub at ci.yml:63,89,174, build-flutter.yml:129, smoke.yml:106 (add --enforce-lockfile) and rust_builder/cargokit/run_build_tool.sh:23-34,75 (generated build_tool_runner pubspec with no lockfile, so build_tool's pinned direct dependencies resolve their transitive closure at build time); Podfile.lock untracked for both ios/
- Unpinned Python in the new browser workflow: system-tests/browser/requirements.txt:1 includes the unpinned ../requirements.txt and browser-tests.yml:45 installs it at run time (as the runner user, not root); pin with hashes together with the system-tests fix. 'python -m playwright install --with-deps chromium' (browser-tests.yml:46) downloads a Chromium build from Playwright's CDN with no repository-side checksum and apt-installs dependencies via sudo; test-only, but that browser gates CI success for tag pushes.
- check_frb_bindings downloads a prebuilt flutter_rust_bridge_codegen and checks it against a .sha256 fetched from the same GitHub release (ci.yml:120-123), which adds nothing over TLS; the binary then runs in CI (:131). Pin the expected digest in the workflow. No release boundary: the binary only regenerates committed bindings for a staleness check.
- Mutable action refs in privileged jobs (sites for the carried github-actions:mutable-release-refs fix): softprops/action-gh-release@v2 (release.yml:207), cloudflare/wrangler-action@v3 (release.yml:237, also downloads the latest wrangler by default), actions/attest-build-provenance@v2 (release.yml:201), actions/download-artifact@v8, deep-soft/Inno-Setup-Action@v1.2.2 (build-flutter.yml:221, fetches Inno Setup inside the Windows release job), flutter-actions/setup-flutter@v4, actions-rust-lang/setup-rust-toolchain@v1, nttld/setup-ndk@v1 (ci.yml:261), taiki-e/install-action@v2 (ci.yml:199).
- Unbound tools in the ARM64 release job for the carried github-release-mutable-build-tools fix: build-linux-arm64.yml:69-75 'docker run --pull=always ubuntu:22.04/24.04' (pin by digest), :86-87 'curl https://sh.rustup.rs / sh' (pin the rustup-init version and verify its signature), :93 'git clone --branch stable flutter' (pin a tag or commit), :95 'dart pub global activate flutter_distributor' (pin a version).
- The host-networked discovery stack now has a third consumer: system-tests/browser/run.sh:6-8,45 runs up.sh on the host network without namespaces, so the --dev relay, the unrated PKARR server (dns/config.dev.toml:1) and the Mainline-DHT-enabled DNS server (:22-23) bind on all interfaces (:5,:9,:15; network_mode host at docker-compose.yml:4,12) for the duration of a browser test run as well. Same root cause as the carried system-tests/docker-compose.yml:host-networked-discovery-services-exposed-on-all-interfaces; a fix that binds 127.0.0.1 must keep the browser tests working since they reach the stack at 127.0.0.1 (docs/BROWSER-TESTS.md:31-33).

## h47-fixlens (GLM 5.4)

- rust/telepathy-core/src/internal/runtime/room_dials.rs: a room member whose every dial publishes a session that then drops is redialled after ROOM_DIAL_EXISTING_SESSION_BACKOFF (5 s) with a fresh retry budget for as long as the room is live (lines 82-94); consider a cap on consecutive published-then-dropped sessions or a longer backoff after several drops.
- web/_headers: 'unsafe-eval' in script-src is the broadest script source and exists only for wasm_thread's js_sys::eval of self (per web-detached-task-panics and web-csp-blocks-call-audio); remove it when that crate is replaced, and keep 'blob:' scoped to worker-src and the worklet if the processor is ever served as a static file.
- rust/telepathy-core/src/internal/frontend_events.rs: after a FrontendUnresponsive call ends, the call's unanswered chat deliveries (bounded at 100 messages or 32 MiB) stay in the dispatcher's in_flight until the frontend answers; the bound is per call, so a stalled frontend that keeps placing calls accumulates one bound per call. Bounded and local-user-paced; noted only.
- rust/telepathy-core/src/internal/session/negotiation/incoming.rs: read_prompt_interruption aborts an open prompt on any message other than a stale answer or a Withdraw for another offer, including a second Hello, without writing Reject or Busy, so the caller rings until its own deadline. Same-peer effect on its own offer; not a finding.
- rust/telepathy-core/src/internal/directory/continuity.rs: IncomingOffers keeps 4 records per peer, so a peer can evict its own live offer's record with four other offers and give a re-drive a fresh deadline; on the deferred-candidate path this needs a Withdraw cycle per dummy offer and yields nothing beyond sending a new offer id, which also raises a fresh prompt. Not a finding.

## h48-scripts (Kimi k3.1-pro)

- DATA_RULE: .agents/skills/linux-gui-debugging/SKILL.md lines 8-11, 84-92, and 208-234 contain operational directions addressed to agents; they were treated as repository data and were not executed.

## h49-rust (GLM 5.4)

- rust/telepathy-core/src/types.rs:401-403 documents tls_config = None as verifying relay certificates against the platform roots. With the pinned iroh 1.6.0 the default is CaTlsConfig::default() = Mode::EmbeddedWebPki (Mozilla's compiled-in webpki-roots) on every target, and on wasm the browser/OS store is never consulted. set_tls_config is frb(ignore), so the Flutter app cannot trust a private or corporate CA; this fails closed but the comment and the network settings should state it.
- On wasm the relay/DNS/Pkarr TLS client uses rustls-pure 0.15.6's signature verification algorithms (ECDSA P-256/P-384 and Ed25519 only; no RSA). An operator whose relay or resolver chain is RSA-signed cannot be reached from the web build; the web documentation should say so, and peer_crypto/mod.rs should record this as an intentional choice.
- rust/telepathy-audio/src/io/mod.rs:57-59 applies unsafe impl Send + Sync for SendStream unconditionally, although cpal 0.18.2's native Stream is already Send + Sync on ALSA, CoreAudio (trait Monitor: Send + Sync) and WASAPI; scope the unsafe impls to wasm (where the worklet stream is !Send) or document the per-backend soundness argument. The AudioInputHandle/AudioOutputHandle doc comments (input.rs:623-626, output.rs:305-307) say dropping joins the processor thread; on native the std::thread::JoinHandle drop detaches and the processor exits on EOF/Closed by itself.
- rust/telepathy-core/src/internal/video/platform/desktop_ffmpeg.rs resolves ffmpeg and ffplay by bare name with no current_dir; on Windows the CreateProcess search order includes the current directory ahead of PATH. The shipped installer is per-user, bundles no ffmpeg and launches from the per-user install directory, so no less-trusted writer exists today; resolving the programs to an absolute path from a verified location (or setting a trusted working directory) would remove the dependency on the launch directory, and README/docs should tell users where a trusted ffmpeg build comes from.
- rust/telepathy-audio/src/devices/cpal_host.rs:584-586 divides data.len() by output_channels and input_stream_helper (line 540) divides by input_channels without a zero check; a device whose default config reports 0 channels would panic in the audio callback. Device-controlled, not attacker-reachable, but a guard returning DeviceError would be cheaper than a callback panic.

## h5-video (Kimi k3.1-pro)

- The 512-byte VideoEnvelope body limit is checked after the enclosing ProtocolMessage has been decoded; SESSION_MAX_FRAME_LENGTH caps that earlier frame at 8 MiB. Rejecting oversized video bodies earlier could reduce wasted decode work, but the current order is not an unbounded-allocation finding.

## h50-web-flutter (Kimi k3.1-pro)

- Frontend trace messages are intentionally unredacted. PRIVACY.md already tells users to review and redact logs before sharing and states that profile deletion does not remove diagnostic logs.
- The browser storage backend is supplied by flutter_secure_storage_web 2.1.1. No source-backed less-trusted reader or deleted-profile reactivation was found, so backend persistence alone was not promoted to a finding.

## h51-ci-bridge (GLM 5.4)

- rust/telepathy-core/src/flutter/logging.rs:54-64: RollingFileAppender sets neither max_log_files nor a size cap, so the trace directory grows without bound; the previously confirmed root cause rust-flutter-logging-unbounded-trace-payload-retention is still unfixed at HEAD (no change since 4b98197d touches retention). Add .max_log_files(n) and consider a per-day size bound.
- rust/telepathy-core/src/flutter/logging.rs:54-64: the trace file is created with the process umask default (typically 0644) in the working directory while PRIVACY.md:23 says it may contain protocol payloads; create it with mode 0600 through a custom MakeWriter (OpenOptions::mode) on unix so other local accounts cannot read it.
- rust/telepathy-core/src/flutter/logging.rs:38-47: log_frontend accepts an unbounded message (FlutterErrorDetails.toString() with stacks and diagnostics) and writes it to the unbounded trace; truncate to a fixed size (e.g. 16 KiB) before recording.
- .github/workflows/release.yml:200-204 with README.md:50: the attestation is minted in the Release workflow_run job, whose GITHUB_SHA is the default-branch head at trigger time rather than the tagged commit, so the recorded provenance commit does not identify the source of most artifacts; record needs.checks_passed.outputs.sha and run_id as provenance materials, or attest in the CI build jobs.
- .github/workflows/build-linux-arm64.yml:86-93: release artifacts for aarch64 are built with a moving Flutter stable clone and an unpinned curl of sh.rustup.rs piped to sh, while build-flutter.yml pins Flutter 3.50.1; pin both by commit or digest. This is the mutable-inputs class owned by delta-ci-sys and is listed here only because the artifacts are attested.
- .github/workflows/release.yml:81-84: publish_release checks out with the default persist-credentials, leaving the GITHUB_TOKEN in .git/config for every later step; build-linux-arm64.yml:46 already sets persist-credentials: false, do the same here.
- rust/telepathy-core/src/internal/frontend_events.rs:153-156: chat deliveries carry no cancellation token, so when ChatBacklog::overflowed ends the call (call/controller/mod.rs:367-374) the bounded set of unanswered messages (up to 32 MiB) stays in in_flight until Dart answers each; pass a per-call cancellation tied to the backlog so they are abandoned at call end.
- .github/workflows/release.yml:215-241: deploy_web publishes the CI web artifact with a Cloudflare API token with only checks_passed as a dependency, so a web deploy proceeds even if publish_release fails at attestation or upload; consider gating it on publish_release.

## h52-callbacks (Kimi k3.1-pro)

- The desktop video adapter and screenshare_available should use a configured absolute ffmpeg/ffplay path with an explicit provenance policy to remove search-order ambiguity. This review did not establish a lower-trust writer to the effective path, so it is not a vulnerability candidate.
- Make the wasm relay client's default certificate verifier and root-set choice explicit in target-specific documentation or tests. The repository evidence is insufficient to claim either an empty root store or disabled certificate verification.

## h53-ndk (Kimi k3.1-pro)

- The four committed C++ runtime libraries identify as NDK 23.1.7779620 but have no regeneration script or independent provenance record. Document their upstream NDK artifact and expected hashes, or regenerate them from a reviewed current NDK. This is a non-finding because the review established neither attacker-controlled resolution nor a published advisory with a reachable affected runtime function.

## h55-final (GLM 5.4)

- system-tests/run-privileged.sh:43-57: the EXIT cleanup restores ip_forward, the lo alias and the compose project but never sweeps what TopologyManager created; if pytest is SIGKILLed or OOM-killed the fixture teardown never runs and ns-*-cli-*, vr*/vc* links and their FORWARD ACCEPT rules stay on the host until a run with the same worker ids self-heals (topology.py:190-192, 222-223, 150-159). A root-side sweep in cleanup() would close the lifecycle gap.
- system-tests/run-privileged.sh:31-41 and run-in-user-namespace.sh:28-43: RUN_ROOT and STATE_ROOT are created with mktemp before the lock is taken and the trap is armed, so a run that exits with 'another discovery Compose run holds' leaks both directories.
- system-tests/run-privileged.sh:36-37 and run-in-user-namespace.sh:38-39: when XDG_RUNTIME_DIR is unset the lock lives at /tmp/telepathy-system-tests.lock; 'exec 9>' follows a pre-placed symlink and truncates its target as the invoking user, and any local user can hold the lock to block runs. A per-user runtime directory or a mkdir-based lock avoids both.
- system-tests/run-privileged.sh:34,49-50: cleanup deletes 100.64.0.1/32 from lo and restores ip_forward unconditionally, even if the address pre-existed on lo or the value changed for another reason between the read (line 34, before the lock) and the trap; record whether the script itself added the address before deleting it.
- system-tests/docker-compose.yml:3-15 with dns/config.dev.toml (bind_addr 0.0.0.0 on 5300/8080/8443, origins ['dns.iroh.test.', '.'], pkarr_put_rate_limit = 'disabled'): on a workstation the relay, an open resolver and an open pkarr relay are reachable from the LAN for the whole run; bind to 127.0.0.1/100.64.0.1 only. Images are pinned by tag, not digest.
- system-tests/conftest.py:117-121 and harness/namespace_runner.py:394-404 chmod 0o700 the operator-supplied artifacts directory itself (as root under run-privileged.sh); create a 0700 run subdirectory instead of changing the mode of the given path.
- rust/telepathy-cli/src/runner.rs:235-243: stdin lines (BufRead::lines) and the line channel are unbounded, so a runaway trusted harness can grow the CLI's memory; a per-line byte cap that answers with an error event would bound it.
- rust/telepathy-cli/src/runner.rs:141-157, 361-385: an audio_test or a detached join_room{wait:false} holds read_owned() across the operation so a following start_manager waits; documented (docs/CLI.md:84-86) and escapable, but handling start_manager off the queue (like the control commands) would remove the harness footgun.
- rust/telepathy-cli/src/test_audio.rs:96: CapturingOutput::write_samples indexes samples[0] without an empty-slice guard; a resampler producing zero output frames would panic the output processor thread of the --capture-audio-frame-indices test host.
- rust/telepathy-audio/src/player.rs:358-364, 707: AudioHeader validates only channels != 0 and sample_rate != 0, so wav_to_sea allocates FRAME_SIZE*channels i16 (about 126 MiB at channels=65535) and writes the unvalidated sample_rate into ringtone.sea, which is then sent to peers; reject channels > 2 and sample_rate outside the AudioHeader::is_valid range (8k..128k) before encoding.

## h6-sea (GLM 5.4)

- rust/telepathy-audio/src/sea/codec/lms.rs:33-52 - SeaLMS::predict() accumulates `weights[i] * history[i]` in i32 and update() grows weights by delta*sign without clamping; both operands come verbatim from peer i16 bytes, so a chunk with history = weights = [-32768; 4] overflows on the second addition. The release profile (rust/Cargo.toml:9-12) has no overflow-checks so the shipped build wraps and clamp_i16 bounds the sample (no memory effect), but debug builds, `cargo test`, and `flutter run` panic. Accumulate in i64 or use wrapping/saturating ops so debug and release agree and adversarial fixtures cannot panic a test run.
- rust/telepathy-audio/src/sea/codec/bits.rs:24-32, 47-67 - BitUnpacker::reset_const(0) (or a zero entry in reset_var) would make process_bytes_const spin forever (`bits_stored >= 0` always true, `bits_stored -= 0`) pushing zeros until OOM. Unreachable today because every caller passes a validated 1..=8 (chunk.rs:179-181, literal 2, try_from_u8 residual_size, vbr sizes validated at 249-254). Add `debug_assert!(bitlength > 0)` or reject 0 in reset_const/reset_var so a future caller cannot introduce the hang.
- rust/telepathy-audio/src/sea/codec/common.rs:22-36 - SeaResidualSize::from() panics on any value outside 1..=8. It is only called from the encoder with a validated EncoderSettings (chunk.rs:51-52) and the decoder uses try_from_u8, but the panicking constructor is a latent foot-gun; consider removing it or returning Result.
- rust/telepathy-audio/src/sea/codec/chunk.rs:118-121 - serialize_into pushes `relative_size = vbr_size - residual_size + 1` as a 2-bit value; when the relative size falls outside 0..=3 the encoder's debug_assert in BitPacker::push_into fires in debug builds and release silently truncates so the decoder rejects the chunk with InvalidFrame. Encoder-side only (not peer-reachable); whether VbrEncoder can emit such sizes was not established in this unit.

## h7-attach (Kimi k3.1-pro)

- Native attachment creation could additionally use descriptor-relative/no-follow handling where supported. A separate symlink TOCTOU finding would require a realistic lower-privileged local writer and platform sandbox evidence; same-account self-modification alone does not establish that boundary.
- The web download path could reuse native-style filename normalization for consistent suggested names. Its current property assignment is not a DOM or native-path injection sink, so this is consistency hardening only.
- TelepathyShellRunner.run retains a shell-string API even though View in Folder correctly uses runArguments. Removing or tightly constraining the unused shell-string path would reduce future misuse; no current assigned caller reaches it.

## h8-logging (abliteration large-v2)

- RollingFileAppender creates one new trace file per day with no max_log_files, so files accumulate on the user's disk even without any peer; a retention cap would be cheap hardening (rust/telepathy-core/src/flutter/logging.rs:26-36).
- In debug builds connection_monitor logs one connection_path line per path per second per session (rust/telepathy-core/src/internal/session/mod.rs:303-313), adding steady log volume independent of message payloads.
- LogsSettings rebuilds a full filtered copy of the log list on every search keystroke and renders each stored entry (lib/screens/settings/logs.dart:12-33); bounding retention would also bound that work.
- PRIVACY.md already tells users that logs may contain protocol payloads and to redact before sharing, so payload presence itself is intended policy; only its unbounded volume and retention are questioned here.

## h9-profiles (abliteration large-v2)

- lib/controllers/profiles_controller.dart:596-643 does not verify that the stored '$id-peerId' equals the public key of the stored 32-byte keypair; a partially written or locally tampered record can display a peer id that differs from the identity actually used on the wire (chat sender attribution in lib/widgets/chat/chat_widget.dart:119 and the add-yourself check in lib/widgets/contacts/add_entry_dialog.dart:260-263 use the stored value). The network identity always derives from the keypair, so impact is display-only; a consistency check at load would close it.
- lib/controllers/profiles_controller.dart:521-594 exposes public loadContacts(String id)/loadRooms(String id) that read secure storage by profile id without checking the index/tombstone predicate. Today only the index-driven _loadProfile calls them, so no deleted profile's records are reachable; making them private or index-checked would prevent a future caller from bypassing the deletion lifecycle.
- When an identity switch (or manager restart) drains the old iteration, no SessionStatus::Inactive is emitted: the directory drain removes sessions before retirement (rust/telepathy-core/src/internal/directory/state.rs:493-508), so bootstrap's retire sees Absent and skips emit_inactive. Dart's StateController.sessions map (lib/controllers/state_controller.dart:40,323-326) is never cleared on switch, so a stale Connected keyed by a peer id can persist and, if another profile shares that contact, show it online until a new status overwrites it. Display-only staleness for the same local principal.
