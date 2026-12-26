# SEC-050 — Target-profile contacts are admitted on the origin identity before an identity switch commits

**Final status (2026-12-22): fixed.** The core admits only the contacts of the identity it runs. Branch: `security-4-admission`. Regression test: `a_contact_of_the_next_profile_is_refused_until_the_switch_commits` in `rust/telepathy-core/tests/core_integration_test/session/admission.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: The window is the interval between the frontend's active-profile assignment and commit's cancellation of the origin revision on the Rust side, which is an FRB dispatch plus microseconds of synchronous work; admission inside it needs the peer's connection to clear two frontend lookups and a directory turn before that cancellation. The peer must also know the origin profile's endpoint id and dial into the window, for example by redialing while the user switches profiles.; impact low: A peer unknown to the origin profile is admitted and published as a live session (control stream exchanging KeepAlive) on the origin identity, breaking per-profile contact isolation and giving the peer an admission oracle that links the origin endpoint to the target profile. The prepared switch holds the call slot in IdentitySwitch, so a direct-call Hello is answered Busy and a room Hello is rejected; no call, chat or media can follow, and the session is torn down when commit cancels the origin revision.) |
| Confidence | high: Every trace line was read in source and the defect was reproduced deterministically twice with a fail-first integration test through the real handle over the in-process relay; the log trace shows the origin manager iteration admitting the target-only peer. The only unobserved element is how often the Dart event loop lands a lookup inside the production window, which affects likelihood only. |
| Fingerprint | `identity-switch-target-contacts-admitted-by-origin` |
| Review chain | found by Kimi k3.1-pro (h40-runtime) → reproduced by GLM 5.4 (v68) → final check by Kimi k3.1-pro (f158) |
| Coverage units | `rust%2Ftelepathy-core%2Fsrc%2Fflutter.rs%23prepare_identity_switch%2Bset_identity :: lib%2Fcontrollers%2Fprofiles_controller.dart%23flutter_secure_storage%20namespace`, `rust%2Ftelepathy-core%2Fsrc%2Finternal%2Fflutter.rs%23prepare_identity_switch%2Bset_identity :: lib%2Fcontrollers%2Fprofiles_controller.dart%23flutter_secure_storage%20namespace` |

## Where the defect is

**Root cause.** Incoming admission derives a peer's authority from a mutable frontend callback (CoreCallbacks::get_contact in Sessions::accept_incoming_session, connect.rs:54, and again in Sessions::initialize_session, bootstrap.rs:65) instead of from the contact snapshot that belongs to the running runtime revision. Between prepare and commit, PreparedIdentitySwitch holds only the outgoing-start gate and the call-slot lease (intent.rs:555-571); it changes nothing about the running revision, whose iteration keeps accepting and admitting until commit calls advance (intent.rs:232-233). Because the Dart controller flips the active profile first, the callback answers with the target profile's contacts while the origin revision is still the one admitting.

**Intended behaviour.** From the moment a switch is prepared until the origin revision is drained, the origin endpoint must authorize incoming peers only against the origin revision's own contacts and rooms; a peer unknown to the origin profile is closed as an unknown peer regardless of what the frontend's active profile says. Peers of the target profile are admitted only on the target endpoint after commit applies the new revision.

### Trace
- **entrypoint** `lib/controllers/profiles_controller.dart` (485) — The controller assigns _activeProfile to the target profile and only then awaits prepared.commit() on the next line, so from here on every frontend contact lookup resolves against the target profile while the origin revision still runs.
- **propagation** `lib/main.dart` (167) — The backend callback resolves the peer through profilesController.contacts (line 169) and returns the matching target-profile contact to the core.
- **propagation** `lib/controllers/profiles_controller.dart` (110) — The getter returns _currentProfile().contacts, which is the target profile after line 485.
- **propagation** `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (165) — The origin revision's loop keeps accepting endpoint connections and spawns accept_incoming_session for each until its scope is cancelled, which happens only inside commit.
- **propagation** `rust/telepathy-core/src/internal/session/connect.rs` (54) — The origin worker asks the frontend for the peer's contact and treats any returned contact as admission; the unknown-peer close at line 69 is reached only when the callback returns None.
- **propagation** `rust/telepathy-core/src/internal/session/bootstrap.rs` (65) — The worker asks the frontend again and builds the session state from the returned target-profile contact; line 91 reads local_peer from the still-current origin identity.
- **sink** `rust/telepathy-core/src/internal/session/bootstrap.rs` (96) — directory.admit publishes the session for the target-only peer on the origin revision, which then runs its control stream under the origin identity.

### Evidence
- `lib/controllers/profiles_controller.dart` (485) — _activeProfile = id executes before await prepared.commit() on line 486; listeners are notified only in the finally after commit, so the frontend describes the target profile while the origin revision still admits.
- `lib/controllers/profiles_controller.dart` (110) — contacts reads _currentProfile().contacts, so the authority seen by getContact changes at line 485.
- `lib/main.dart` (167) — getContact resolves peers through profilesController.contacts at line 169.
- `rust/telepathy-core/src/internal/runtime/intent.rs` (232) — advance cancels the previous revision's token at line 233; it is reached from commit through replace_desired_runtime_infallible (lines 574-579), never from prepare.
- `rust/telepathy-core/src/internal/runtime/intent.rs` (555) — prepare_switch only stores the target identity and contacts and holds identity_session_gate (line 561) and the call-slot lease (line 562); it changes nothing about the running revision or its admission.
- `rust/telepathy-core/src/internal/runtime/manager/mod.rs` (139) — identity_session_gate is taken only by outgoing starts (record_start at intent.rs:349 and start_session here at lines 139 and 146); incoming admission never consults it.
- `rust/telepathy-core/src/internal/runtime/manager/iteration.rs` (165) — The origin iteration keeps accepting connections and spawning incoming workers until its scope is cancelled.
- `rust/telepathy-core/src/internal/session/connect.rs` (54) — Admission uses the callback's answer; the unknown-peer close at line 69 is only for None.
- `rust/telepathy-core/src/internal/session/bootstrap.rs` (65) — A second frontend lookup builds the session; line 91 reads the origin identity and line 96 admits the peer.
- `rust/telepathy-core/src/internal/session/negotiation/incoming.rs` (73) — A direct-call Hello from the admitted peer is answered Busy because reserve_incoming finds the slot held in IdentitySwitch (directory/state.rs:558-560); a room Hello is rejected at lines 58-68. This bounds the impact to session admission.
- `rust/telepathy-core/src/internal/call/slot.rs` (17) — IdentitySwitch is the call-slot state held by the prepared switch.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_identity_switch.rs` (204) — The test assigns the target contacts to the active profile at line 204 and releases the parked lookup at line 205 before any commit; the origin handle published a session for the target-only peer and the assertion at line 223 failed twice.

## Mechanism

ProfilesController._switchActiveProfile assigns the active profile (lib/controllers/profiles_controller.dart:485) before it awaits prepared.commit() (line 486). The running origin revision is cancelled only inside commit, so until then its endpoint keeps accepting connections and every incoming peer is admitted through the getContact callback (lib/main.dart:167), which resolves the peer against whichever profile is active at that moment. A peer saved only in the target profile therefore passes the origin revision's admission and is published as a live session on the origin identity, with which the origin profile has no contact relationship. Reproduced with a fail-first integration test: the origin handle's revision published a session for the target-only peer and exchanged KeepAlive frames on it before any commit, and never reached the unknown-peer refusal.

## Reproduction (fails on current master)

- Test: `sec_identity_switch_target_contacts_admitted_by_origin`
- Files: `rust/telepathy-core/tests/core_integration_test/main.rs`, `rust/telepathy-core/tests/core_integration_test/sec/mod.rs`, `rust/telepathy-core/tests/core_integration_test/sec/sec_identity_switch.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_identity_switch_target_contacts_admitted_by_origin)'
```

- Native interface and input: A remote iroh peer that the target profile has saved as a contact and the origin profile has not. It knows the origin profile's endpoint id and dials it while the user switches to the target profile.

- Payload / fixture: `An ordinary session dial to the origin endpoint id (ALPN telepathy session, equivalent to try_start_session); no crafted bytes are needed.`

Observed result: panicked at telepathy-core/tests/core_integration_test/sec/sec_identity_switch.rs:223:40: "origin revision admitted the target-only peer a11fb66943296564e782cb7546f5f974bb6c33915f5c6401d5ac4d94740da1e6 before commit: flipping the frontend's active profile alone published session 8057f76a-39f9-4c1d-bce1-265556183589 on the origin identity". The captured log shows manager.run{manager.id=037b4e19...} event="incoming_connection", then under the same manager session.init{peer.nickname="Target-only peer" session.role="listener"} and KeepAlive frames on that session; unknown_peer_connected never appears. Reproduced twice, 0.59 s each.

## Conditions

- The remote peer is a saved contact of the target profile and unknown to the origin profile; it must also know the origin profile's endpoint id to dial it.
- The local user initiates a profile switch in the Flutter app.
- The peer's connection must be admitted by the origin revision between the frontend's active-profile assignment (profiles_controller.dart:485) and commit's cancellation of that revision; the Dart event loop runs pending getContact requests during the await on line 486.
- A prepared switch is outstanding and not committed; the target profile's contacts contain the peer and the origin profile's contacts do not.

## Suggested fix

Authorize incoming admission against the running revision instead of the live frontend view. The revision already carries snapshot.contacts in DesiredRuntime (intent.rs): pass the admitting revision's contact snapshot into the incoming worker (connect.rs:54 and bootstrap.rs:65) and resolve the peer against it, consulting the frontend only for peers the revision does not know when no switch is prepared; or set a flag on RuntimeIntent in prepare_switch (intent.rs:555), cleared on commit and drop, that accept_incoming_session checks before the lookup so it closes new connections while a switch is outstanding. Independently, reorder ProfilesController._switchActiveProfile (lib/controllers/profiles_controller.dart:485-486) so the active profile changes only after commit has applied the new revision.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
