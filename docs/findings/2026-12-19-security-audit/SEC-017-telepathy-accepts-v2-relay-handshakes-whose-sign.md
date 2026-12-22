# SEC-017 — Telepathy accepts V2 relay handshakes whose signatures can be replayed across relays

**Final status (2026-12-22): fixed.** The endpoint requires relay handshake V3. Branch: `security-11-tooling`. Regression test: `relay_without_the_url_bound_handshake_is_refused_with_its_reason` in `rust/telepathy-core/src/internal/runtime/endpoint/tests.rs`, `relay_with_the_url_bound_handshake_brings_the_endpoint_online` in `rust/telepathy-core/src/internal/runtime/endpoint/tests.rs`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: No application-layer authorization is needed, but exploitation requires the victim to dial an attacker-controlled or compromised relay and a second legacy-capable relay session to target.; impact medium: The pinned relay replaces the existing active session for the replayed endpoint ID, enabling cross-relay connection disruption and limited metadata exposure for that client. End-to-end peer message confidentiality and the hybrid peer key exchange are not defeated.) |
| Confidence | high: The unset builder control remains at the same current lines, and the endpoint diff since 4b98197d contains only the FrontendEvents type migration. The real Telepathy startup path again completed through a V2-only local relay in 0.257 seconds. No stronger payload-confidentiality impact is inferred. |
| Fingerprint | `telepathy-core/runtime/endpoint.rs:relay-handshake-min-protocol-version-unset` |
| Review chain | reproduced by Kimi k3.1-pro (v14) → final check by GLM 5.4 (f141) |
| Coverage units |  |

## Where the defect is

**Root cause.** rust/telepathy-core/src/internal/runtime/endpoint.rs:37-41 constructs the iroh endpoint without calling min_relay_protocol_version(RelayProtocolVersion::V3). The pinned iroh 1.6.0 builder defaults the minimum to RelayProtocolVersion::OLDEST (V1), permitting V1/V2 challenge signatures that omit the canonical relay URL. The changes since 4b98197d only replace the manager-state dispatcher type in this file and do not alter relay negotiation.

**Intended behaviour.** Every relay connection must negotiate V3 or newer so the challenge signature is bound to the canonical URL the client dialed. A relay that cannot meet that minimum must not authenticate the client or make the Telepathy manager ready.

### Trace
- **entrypoint** `rust/telepathy-core/src/internal/runtime/endpoint.rs` (150) — A configured home relay or peer-associated remote relay negotiates with the endpoint during bind. Its selected protocol version and challenge remain lower-trust network input.
- **propagation** `rust/telepathy-core/src/internal/runtime/endpoint.rs` (37) — The builder chain sets identity, crypto provider, ALPN, and relay mode but never raises the relay protocol minimum, leaving iroh at V1 and allowing V2 selection.
- **propagation** `rust/telepathy-core/src/internal/runtime/endpoint.rs` (120) — Custom relay maps replace only RelayMode and inherit the unset minimum. The default relay path at line 41 has the same behavior.
- **sink** `rust/telepathy-core/src/internal/runtime/endpoint.rs` (169) — endpoint.online() completes after the legacy relay accepts the unbound ClientAuth, so setup_endpoint returns a ready endpoint. The current regression rerun reached this boundary through a V2-only relay.

### Evidence
- `rust/telepathy-core/src/internal/runtime/endpoint.rs` (37) — Endpoint::builder(presets::Empty) starts the chain without min_relay_protocol_version.
- `rust/telepathy-core/src/internal/runtime/endpoint.rs` (41) — The default path configures RelayMode without constraining the relay handshake protocol version.
- `rust/telepathy-core/src/internal/runtime/endpoint.rs` (120) — The custom relay path likewise changes only RelayMode, so both configuration paths accept legacy negotiation.
- `rust/telepathy-core/src/internal/runtime/endpoint.rs` (71) — RequireHybridPeerKx remains installed for peer connections. It does not bind relay ClientAuth signatures and limits the demonstrated impact to relay sessions.
- `rust/telepathy-core/Cargo.toml` (62) — The native build uses iroh 1.x, and Cargo.lock resolves iroh and iroh-relay 1.6.0. Those pinned sources provide the V3 minimum and document legacy replay and duplicate-session replacement.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_relay_protocol.rs` (25) — The regression fixture deliberately leaves relay_urls unset. In pinned iroh-relay 1.6.0 this excludes V3 and makes V2 the newest selectable protocol.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_relay_protocol.rs` (48) — The test invokes build_client with a generated dummy identity and the legacy loopback relay, exercising the production endpoint builder without mocking the code under test.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_relay_protocol.rs` (66) — The security assertion fails when startup completes through the legacy relay. The current run failed at this assertion in 0.257 seconds.

## Mechanism

RuntimeIntent::setup_endpoint still leaves iroh relay protocol minimum at OLDEST (V1), so a relay can select V2 and obtain a ClientAuth signature that is not bound to the dialed relay URL. The pinned iroh-relay implementation permits that signature to be replayed to another relay, where the same endpoint ID replaces the previously active connection. A malicious relay can therefore disrupt the client session on another relay and observe resulting relay metadata. Peer-to-peer QUIC/TLS remains protected, so this does not establish message decryption or peer-authentication bypass. The current native loopback rerun through the real build_client path completed manager startup through a V2-only relay in 0.257 seconds.

## Reproduction (fails on current master)

- Test: `sec_relay_protocol::sec_relay_handshake_requires_url_bound_v3`
- Files: `rust/telepathy-core/tests/core_integration_test/main.rs`, `rust/telepathy-core/tests/core_integration_test/sec/sec_relay_protocol.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_relay_handshake_requires_url_bound_v3)'
```

- Native interface and input: A malicious relay operator selects V2, receives a valid challenge signature that lacks relay-URL binding, and can replay it to another legacy-capable relay as the victim endpoint ID.

- Payload / fixture: `One loopback iroh-relay 1.6.0 server with relay_urls=None, plus a freshly generated dummy Telepathy identity; no production relay, identity, DNS or Pkarr service is used.`

Observed result: FAIL in 0.257 seconds at sec/sec_relay_protocol.rs:66: Telepathy completed startup through a V2-only relay; the endpoint must require the URL-bound V3 handshake.

## Conditions

- The attacker needs no Telepathy contact or room membership; operating or controlling a relay that the client dials is sufficient to obtain the legacy signature.
- The client must connect to the malicious relay as its configured home relay or while dialing a peer associated with that relay; replay affects a second relay session for the same endpoint ID.
- The malicious relay must select V1 or V2, and the relay receiving the replayed signature must accept that legacy handshake. V3-only connections are not affected.
- The source builder is shared across targets; the bounded execution evidence covers the native integration target only, using loopback and dummy identities.

## Suggested fix

Require RelayProtocolVersion::V3 at the endpoint builder, the last trusted configuration point shared by default and custom relay paths. Keep the legacy-relay regression test. Before rollout, confirm that supported production and self-hosted relays run iroh-relay 1.6.0 or newer with canonical relay URLs configured, because incompatible relays will no longer become ready.

Suggested change:

- `rust/telepathy-core/src/internal/runtime/endpoint.rs`:

```rust
let mut endpoint_builder = Endpoint::builder(presets::Empty)
    .min_relay_protocol_version(iroh::RelayProtocolVersion::V3)
    .secret_key(identity.clone())
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
