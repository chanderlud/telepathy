# SEC-027 — Stored profile peer id is loaded without being bound to the stored identity key

**Final status (2026-12-22): fixed.** The peer ID is derived from the key. Branch: `security-6-local-input`. Regression test: `is shown with the peer ID of its own key` in `test/controllers/profiles_controller_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Exploitation requires local modification or corruption of a specific credential-store record before startup, and impact on a new contact additionally requires the user to copy and share the incorrect ID.; impact low: The demonstrated result is persistent identity misbinding and incorrect peer-ID presentation for one local profile, with secondary UI attribution errors. No private-key disclosure, unauthorized remote action, or account takeover was demonstrated.) |
| Confidence | high: The complete current load and clipboard path is visible in source, the baseline diff adds no binding check, and public init reproducibly accepted two valid but mismatched dummy identity values in the v55 fail-first rerun. |
| Fingerprint | `profiles_controller.dart:_loadProfile:stored-peerid-not-bound-to-identity-key` |
| Review chain | found by GLM 5.4 (h43-flutter) → reproduced by Kimi k3.1-pro (v47) → final check by GLM 5.4 (f144) |
| Coverage units | `lib%2Fcontrollers%2Fprofiles_controller.dart%23load%20stored%20profile%20JSON :: lib%2Fcontrollers%2Fprofiles_controller.dart%23flutter_secure_storage%20namespace` |

## Where the defect is

**Root cause.** At lib/controllers/profiles_controller.dart:602-643, _loadProfile treats the stored peer ID as authoritative instead of deriving the public key from the stored secret and comparing the two. The existing peer-ID validator is used for contact input only, and the bridge exposes public-key derivation only as part of new key generation, so no load-time control enforces displayed peer ID == public(stored identity key).

**Intended behaviour.** Before a stored profile can become active or a switch target, its peer ID must equal the public key derived from its exactly 32-byte identity secret. A mismatched record must be rejected through the existing invalid-profile path, or the peer ID must be deterministically recomputed from the key before any consumer can use it.

### Trace
- **entrypoint** `lib/controllers/profiles_controller.dart` (603) — Reads $id-peerId from flutter_secure_storage independently of the identity keypair read on the previous line.
- **propagation** `lib/controllers/profiles_controller.dart` (610) — Checks only that the stored peer ID is non-empty; there is no format validation or comparison with the public key of the stored secret.
- **propagation** `lib/controllers/profiles_controller.dart` (638) — Copies the independent stored string into Profile.peerId.
- **propagation** `lib/main.dart` (269) — main passes only profilesController.keypair to telepathy.setIdentity at line 269, so backend identity is derived from the key rather than the stored peer-ID string.
- **propagation** `rust/telepathy-core/src/internal/call/controller/mod.rs` (306) — DirectCalls::call_controller obtains the runtime key-derived peer ID at line 306. Incoming chat uses this value as receiver at lines 393-399 while Dart later compares it with the stored profile peer ID.
- **sink** `lib/screens/settings/sections/profiles.dart` (290) — Copy Peer ID exports Profile.peerId to the clipboard at lines 290-291 even when it does not match the identity key installed in Rust.

### Evidence
- `lib/controllers/profiles_controller.dart` (602) — The keypair and peer ID are read as two independent secure-storage values.
- `lib/controllers/profiles_controller.dart` (610) — The sole stored peer-ID check rejects only null, empty, or whitespace-only strings.
- `lib/controllers/profiles_controller.dart` (623) — The keypair receives the stronger exact-32-byte validation that lacks a corresponding public-key binding check.
- `lib/controllers/profiles_controller.dart` (638) — The unbound stored peer ID becomes the loaded Profile's public identity string.
- `rust/telepathy-core/src/flutter/utils.rs` (13) — Public-key derivation remains available during generate_keys at line 13, but no bridge function derives an ID from an existing stored secret.
- `lib/main.dart` (269) — The backend receives only the stored keypair at startup at line 269.
- `rust/telepathy-core/src/internal.rs` (442) — set_identity constructs SecretKey from the supplied bytes at lines 442-444, establishing the key-derived backend identity.
- `rust/telepathy-core/src/types.rs` (176) — ChatMessage.is_sender compares the key-derived receiver with the identity string supplied by Dart, so a mismatch changes attribution.
- `lib/screens/settings/sections/profiles.dart` (290) — The profile screen copies the unbound stored peer ID to the clipboard at lines 290-291.
- `test/sec_profile_peer_id_binding_test.dart` (45) — The committed fail-first test requires init to reject a mismatched profile or expose the key-derived peer ID. The v55 rerun failed at line 45 because the unrelated stored ID remained loaded.

## Mechanism

ProfilesController._loadProfile still reads the identity private key and peer ID from separate secure-storage records. It strictly checks key base64 encoding and 32-byte length, but applies only a nonempty check to peer ID before exposing it as Profile.peerId. Startup passes only the key to Rust, whose runtime derives identity from that key, while profile settings copies the independent Dart-side peer ID to the clipboard. A modified or inconsistent stored record therefore still produces a loaded profile whose displayed and shared endpoint ID does not belong to its signing key. The v55 test with two valid independent dummy identities again demonstrates public ProfilesController.init accepting the unrelated peer ID.

## Reproduction (fails on current master)

- Test: `sec_load_profile_rejects_or_rebinds_mismatched_peer_id`
- Files: `test/sec_profile_peer_id_binding_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_profile_peer_id_binding_test.dart
```

- Native interface and input: A local same-user process able to alter the app's stored peer-ID entry before startup. The reproduction uses only in-memory platform stores and dummy identities; it does not assume or test remote access.

- Payload / fixture: `alpha-keypair contains the base64 encoding of a freshly generated dummy 32-byte identity secret.`; `alpha-peerId contains the valid public peer ID from a second, independently generated dummy identity.`; `profilesV2 contains only alpha, activeProfile is alpha, and alpha-nickname is Alice Example.`

Observed result: The v55 test exited 1 at test/sec_profile_peer_id_binding_test.dart:45. The actual loaded peer ID was the unrelated second dummy identity rather than null or the peer ID derived from the stored keypair. The assertion A loaded peer ID must be derived from its identity key or the mismatched profile must be rejected failed. No private key material is included in this record.

## Conditions

- A profile index entry has a valid 32-byte keypair and a non-empty peer-ID record that names a different valid identity.
- The peer-ID record was modified by a local process with write access to that app's credential-store entry, or became inconsistent through corruption or a torn legacy write.
- For the clipboard boundary effect to reach another person, the user invokes Copy Peer ID and shares the resulting incorrect ID.

## Suggested fix

Add a narrow Rust bridge helper near rust/telepathy-core/src/flutter/utils.rs:10 that validates an existing 32-byte secret and returns SecretKey::from_bytes(...).public().to_string(). In ProfilesController._loadProfile immediately after the existing length check at lib/controllers/profiles_controller.dart:623, derive the expected peer ID and reject the profile unless it exactly equals the stored value; the existing _loadProfiles invalid-profile path will remove its index entry without deleting the stored records. Expose the derivation to ProfilesController through an injectable function, as the existing PeerIdValidator does, because lib/core/testing/mock_backend.dart seeds the mock profile with a fixed 32-byte key and the synthetic id mock-peer-self. Regenerate the Flutter Rust Bridge bindings and retain the new regression test.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
