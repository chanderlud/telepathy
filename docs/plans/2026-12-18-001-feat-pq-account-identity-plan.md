---
title: "feat: Post-quantum account identity, linked devices, persistent messages and groups"
type: feat
status: proposed
date: 2026-12-18
---

# Post-quantum account identity, linked devices, persistent messages and groups

**Replace the Peer ID with an account.** A user owns one hybrid post-quantum account key. It lives on their main device, can be restored from a recovery phrase, and signs a certificate for every device. Each device generates its own iroh endpoint key and its own hybrid signing key. A contact is an account, and Telepathy resolves it to a signed list of devices, picks one that is likely online and dials it. Before a session carries anything, both devices prove their account and device identity with hybrid signatures bound to that QUIC connection.

The same identity layer then carries persistent 1:1 messages, a store-and-forward mailbox for recipients who are offline, Signal-style linking of new devices by QR code or pairing code, and groups whose identity comes from their own key instead of their member list. Cloudflare Workers and Durable Objects hold what peers cannot: signed device lists, per-device mailboxes and group membership logs. The services can withhold or delay data, but they cannot forge an identity, read a message or learn who sent it. Calls and messages between online devices keep using iroh.

No backward compatibility or migration is required. The new session protocol takes a new ALPN, existing profiles, contacts and rooms are discarded, and old clients cannot talk to new ones.

See the [domain glossary](../CONCEPTS.md) for current terms. [New concepts](#new-concepts) lists the terms this plan adds; each phase adds its terms to the glossary when it lands.

## Decisions

These were settled with the project owner during planning. Rows marked *default* are recommendations awaiting confirmation. Phase 0 does not freeze test vectors until every *default* row is confirmed.

| Topic | Decision |
| --- | --- |
| Account and device keys | The account root key certifies keys that each device generates itself. Only the main device holds the account secret. A lost or stolen linked device is revoked without rotating the account. |
| Device authority | Only the main device links, revokes and renews devices, as in Signal. There is no transfer flow. Restoring the recovery phrase on a new device makes that device the main device. |
| Account recovery | A 24-word recovery phrase encodes the 256-bit account seed. It restores signing power over the account, not history. |
| Hosted services | Accepted, built on Cloudflare Workers and Durable Objects, designed for low cost, high reliability and global distribution. The free plan is the target for a pilot. |
| Offline delivery | A store-and-forward mailbox on Cloudflare, one per device. |
| Accounts per install | Several accounts per install, one active at a time, replacing today's profiles. |
| Web client | A linked device only, with limited or optional local history. It can never be a main device. |
| 1:1 message encryption (*default*) | Telepathy's own hybrid-authenticated prekey handshake and a ratchet with periodic X-Wing steps, used only for mailbox delivery. libsignal is AGPL-3.0 and Telepathy is MIT, so it is not an option without relicensing. |
| Group encryption (*default*) | Pairwise fan-out to each member device. MLS is revisited when group size or a standard hybrid MLS suite justifies it. |
| Pairing codes (*default*) | QR codes are the primary path and give post-quantum authentication. A typed code uses CPace and gives classical authentication, which the UI states. |
| Contact handles (*default*) | Account IDs, contact QR codes and links. No usernames. |
| Rooms (*default*) | Persistent groups replace member-derived rooms. A group owns its history and can start group calls. |
| Mobile push (*default*) | APNs and FCM wakeups ship as their own phase after the mailbox. |

## Goals and limits

The plan must deliver:

1. Post-quantum authentication of accounts and devices, in addition to the hybrid key exchange that PR #123 already requires on every peer connection.
2. Linking a new device from the main device by QR or typed code, with optional history transfer.
3. Resolving a contact's account to its devices, choosing one that is likely online and dialing it. The data structures already hold several devices per account, so ringing several devices at once is a later change and not a redesign.
4. Persistent 1:1 messages that do not depend on a call, delivered directly when possible and through the mailbox otherwise.
5. Groups with their own cryptographic identity, a signed membership history, persistent messages and group calls.

The design accepts these limits and states them in the product:

- **The seed is the account.** Whoever holds the account seed, through the main device or the phrase, has the same power as the owner. Recovery after loss works. After suspected theft or exposure of the seed, the user creates a new account and contacts re-verify. Devices alert when a roster appears that the main device did not announce (see [Recovery](#recovery)), which makes misuse visible without preventing it.
- **The directory can withhold updates.** It cannot forge a roster, but it can serve an older one until that roster expires. The roster lifetime bounds how long a revocation can be hidden from a contact who learns nothing newer from any other source.
- **Hybrid signatures are transferable.** A signed handshake or initial message proves who sent it. Signal-style deniability would need a different protocol and is not a goal.
- **Cloudflare sees traffic metadata.** It sees IP addresses, timing, sizes, which mailbox a request touches and which mailboxes one deposit request fans out to. Rosters are public by account ID and reveal how many devices an account has. It does not see message contents, sender identities on delivered mail, contact lists, mailbox handles linked to accounts, or group membership.
- **Typed pairing codes are classical.** CPace is a classical PAKE. QR linking carries a 256-bit secret and stays post-quantum.

## Cryptographic suite

All new signatures use **RFC 10073 composite ML-DSA-65 + Ed25519** (`id-MLDSA65-Ed25519-SHA512`) with Telepathy-specific context strings. Both components must verify. Telepathy encodes composite keys and signatures in the RFC's raw form inside its own canonical objects, with no X.509.

| Purpose | Primitive | Notes |
| --- | --- | --- |
| Account root, device signing, group root and admin keys | Composite ML-DSA-65 + Ed25519 | Public key 1,984 B, signature 3,373 B. |
| Asynchronous key agreement (prekeys, ratchet steps) | X-Wing (X25519 + ML-KEM-768) as a bare KEM, combined with HKDF | One pinned X-Wing draft revision, recorded in the suite ID and tested against its vectors. |
| Live transport | iroh QUIC with X25519MLKEM768, enforced by `peer_crypto` | Unchanged from PR #123. iroh's own endpoint authentication stays Ed25519. |
| Hashes, KDF and MAC | SHA-256 and SHA-512, HKDF, HMAC-SHA-256 | Available natively in Workers WebCrypto. |
| Symmetric encryption | ChaCha20-Poly1305 | Per-writer nonce spaces. |
| Typed pairing code | CPace-Ristretto255-SHA512 | Classical, see [Device linking](#device-linking). |

**Crate choices for phase 0.** Start with RustCrypto `ml-dsa` and `ed25519-dalek` (already in the lock through iroh) behind a small RFC 10073 adapter, and cross-check against `libcrux-ml-dsa` and the RFC's test vectors, including vectors with a non-empty ML-DSA context. Use `x-wing` for X-Wing. Planning research compiled these for native and `wasm32-unknown-unknown`; nothing has run in a browser yet. None of the pure-Rust post-quantum crates has an independent audit, so the suite sits behind one internal interface that can switch to `aws-lc-rs` on native or WebCrypto in the Worker.

**Suite identifier.** Every signed object starts with a one-byte format version and a two-byte suite ID. Suite `0x0001` names the composite signature, X-Wing revision, hash, KDF and AEAD above. A client rejects suites it does not know and never falls back to a weaker one.

## Identities and signed objects

### Keys

| Key | Generated | Held by | Use |
| --- | --- | --- | --- |
| Account seed (32 B) | At account creation, from the OS RNG | Main device secure storage and the recovery phrase | Derives the account root key. Never leaves the main device except as the phrase. |
| Account root key | HKDF-SHA-512 from the seed, with separate labels for the ML-DSA seed (`xi`) and the Ed25519 seed | Main device | Signs device certificates and rosters. |
| Account ID | `SHA-256("telepathy/account-id/v1" ‖ suite ‖ account root public key)` | Public | The identity users share and verify. Shown as 52 base32 characters with a `tp1` prefix. |
| Device signing key | Randomly on each device | That device | Authenticates sessions and signs prekeys, sync events and Worker requests. |
| Device endpoint key | Randomly on each device | That device | iroh `SecretKey`. Its public half is the device's `EndpointId`. |
| Device ID | 16 random bytes on each device | Public in the roster | Stable for the life of the installation. Reinstalling or re-enrolling creates a new device ID and new keys. |
| Device prekeys | Randomly on each device | That device | X-Wing keys signed by the device signing key, for mailbox sessions. |
| Mailbox handle | 32 random bytes per device | That device and the contacts it gives a grant to | Addresses the device's mailbox. Not in the public roster. |
| Account sync key | Randomly by the main device, rotated on every revocation | All current devices of the account | Encrypts account sync events between one account's own devices. |
| Group root key | Randomly at group creation | The creator's main device | Signs the group genesis, admin grants and root rotation only. |

The recovery phrase is BIP-39 with 24 words over the 32-byte seed. Derivation labels carry a version, so a later seed format cannot collide with this one.

### Canonical encoding

Signed objects need one exact byte encoding in Rust, WASM and the Worker. The existing `speedy` frames stay for session control messages; signed objects use a small, specified encoding: fixed-width big-endian integers, length-prefixed byte strings and lists, fields in declared order, explicit presence bytes for optional fields, and no maps. A new `telepathy-protocol` crate owns these types, their encoding and verification, and builds for native, browser WASM and the Worker. Its test vectors are committed files, so another implementation could check against them. Decoders reject trailing bytes, non-minimal lengths and duplicate list entries.

### Device certificate

Signed by the account root under the context `telepathy/device-cert/v1`.

| Field | Meaning |
| --- | --- |
| `account_id` | Issuing account. |
| `device_id`, `endpoint_id` | The device and the iroh key it must use on every connection. |
| `device_signing_key` | Composite public key. |
| `role` | `Main` or `Linked`. |
| `platform` | `Native` or `Web`. A web device cannot be main and is dialed through relays. |
| `serial` | Increases with every certificate the account issues, across authority epochs. |
| `authority_epoch`, `issued_at` | Epoch and time of issue. Certificates do not expire on their own; the roster decides whether a device is active. |

During enrollment the main device sends the exact certificate body to the new device, which signs it under `telepathy/device-possession/v1` before the main device publishes anything. The main device keeps that possession signature as an enrollment record. The distributed certificate is the body and the root signature, about 5.4 KB.

### Roster

The roster is the signed list of an account's active devices, signed by the account root under `telepathy/roster/v1`.

| Field | Meaning |
| --- | --- |
| `account_id`, `account_root_key` | The key must hash to the account ID. |
| `authority_epoch` | Increases when a recovery phrase makes a new main device. |
| `version`, `previous_digest` | Version increases by one across the account's whole history, including epoch changes, and chains to the previous roster. |
| `issued_at`, `expires_at` | The main device renews weekly. A roster lives at most 60 days. |
| `devices` | For each active device: certificate digest, device ID, endpoint ID, role and platform. Exactly one native `Main`. Device IDs and endpoint IDs are unique. |
| `revoked` | Device IDs and certificate serials removed so far. |

**Accepting a roster.** A client stores the newest verified roster for every account it knows. It accepts a newer one only if it can link it to the stored one through `previous_digest`. The directory keeps the full roster chain, which changes rarely, and serves the links since a given version. A newer roster that does not link, or two rosters with the same version, is a fork: the client keeps the old one, refuses new sessions with that account and shows a warning. The source of a roster (directory, contact card, handshake, account sync) does not matter, since the signature and the chain decide.

**Time.** Validity checks allow five minutes of clock skew. A client never lets its notion of time move backward past the newest `issued_at` it has verified, so a clock rollback cannot revive an expired roster.

**What a new roster does.** Learning a newer roster or reaching a roster's expiry revalidates everything that depends on it: open sessions with that account's devices, live calls, queued outbox entries, mailbox sessions and group fan-out lists. A session whose peer device is no longer active closes, a call with it ends, and queued mail for it is cancelled. An expired roster blocks new sessions and mailbox sends to that account until a fresh one arrives; existing sessions close as well. This makes the 60-day lifetime a real bound on hidden revocations.

The main device renews whenever it is online and warns its user two weeks before expiry. A main device that stays offline for two months makes its account unreachable until it returns.

### Contact card

A contact card is what users exchange as a QR code or a `telepathy://contact/...` link. The compact form holds the account ID, a display name and a mailbox introduction token (see [Delivery grants](#delivery-grants)), which fits a small QR code. The client fetches the root key and roster from the directory and checks that the key hashes to the ID. A full card with the root key and roster exists for exchange without the directory. Verification compares a safety number derived from both account IDs, as in Signal.

## Session authentication

PR #123 makes every peer QUIC connection use X25519MLKEM768, so live traffic is protected against recording today and decrypting later. It does not authenticate anything beyond iroh's Ed25519 endpoint keys. The new handshake adds post-quantum authentication of the account and device before the session directory admits the connection.

**ALPNs.** The endpoint advertises `telepathy/session/3` for peer sessions and `telepathy/link/1` for linking. Link connections are rejected unless a linking screen is open. The `peer_crypto` policy, hybrid-only on native through the endpoint hook and in the browser provider, covers both. Neither ALPN accepts 0-RTT data.

**Messages.** The dialer opens the first bidirectional stream; no other stream is accepted before admission.

1. **ClientHello**: offered suites, client nonce, the dialer's account ID and certificate, the account ID it expects to reach, the dialer's own roster version and digest, and the version and digest it has cached for the expected account.
2. **ServerHello**: selected suite, server nonce, the listener's account ID and certificate, its own roster head, the head it has cached for the dialer's account, any newer roster the dialer lacks, and the listener's signature.
3. **ClientFinish**: any newer roster the listener lacks and the dialer's signature.
4. **Admit** with the session's privileges, or **Reject** with a generic reason.

**Transcript.** `E = export_keying_material(32, "EXPORTER-telepathy-session-auth-v1", context = ALPN)` after the QUIC handshake completes. The listener signs, under `telepathy/session-server/v1`, the hash of `E ‖ ALPN ‖ ClientHello ‖ ServerHello without its signature`. The dialer signs, under `telepathy/session-client/v1`, the hash of the same input followed by the listener's signature and `ClientFinish` without its own signature. Every field above is inside one of these hashes, including the offered and selected suites, so stripping a suite or reflecting a role breaks a signature. A missing exporter is a failure.

**Order of checks on the listener.**

1. Bound the work: at most 16 handshakes in progress per endpoint and 4 per remote IP, 64 KiB per pre-admission frame, 10 seconds in total. The accept loop in [iteration.rs](../../rust/telepathy-core/src/internal/runtime/manager/iteration.rs) enforces these limits before it spawns a worker.
2. Look up the claimed account ID in local policy: a contact, a member of a group the user belongs to, or one of the local account's own devices. If it is none of these, reject generically, before any directory request, signature verification or signing.
3. Check that the certificate's `endpoint_id` equals `connection.remote_id()`, that the certificate chains to the pinned root, and that the device is active in a current roster at least as new as the cached one, fetching the roster only for an allowed account.
4. Verify both signature components, then sign.
5. After the dialer's signature verifies, recompute privileges, since a roster exchanged during the handshake may have changed them.

The dialer runs the same checks against the account it meant to reach.

**Privileges.** Admission returns a set: *contact* (direct calls and 1:1 messages), *group member* for specific group IDs (group calls and group messages for those groups only), and *own device* (account sync and, for the main device, device management). A peer that is only a group member cannot place a direct call by leaving out the group context; today's room-hash check in [incoming.rs](../../rust/telepathy-core/src/internal/session/negotiation/incoming.rs) falls through to a direct call, so negotiation must check the privilege first.

**Size.** A cold handshake sends one certificate (device key and root signature) and one handshake signature, about 8.8 KB each way. Cached certificates cut that to the 3.4 KB signature.

**Glare and sessions.** Collision resolution in [collision.rs](../../rust/telepathy-core/src/internal/directory/collision.rs) keeps comparing the two devices' endpoint keys, since a collision is between two devices. All three connection paths in [connect.rs](../../rust/telepathy-core/src/internal/session/connect.rs) (inbound, direct dial and room dial) authenticate before candidate handoff. Sessions stay keyed by remote endpoint in the directory, with an index from account to its device sessions, and account availability aggregates over its devices.

## Resolving and dialing an account

A contact is an account ID with a pinned root key, a cached roster and per-device history. Starting a session or a call names the account. The runtime resolves it to a device in three steps, all under one deadline of 20 seconds.

1. **Roster.** Use the cached roster unless it has expired, the last dial pass failed, or a peer showed a newer version during a handshake. Otherwise fetch it from the directory with `If-None-Match` on the cached digest. Contacts with open sessions refresh at most once a day. If the directory is unreachable, an unexpired cached roster is enough.
2. **Candidate order.** Active devices in this order: one with an authenticated session already open; ones the directory reports as recently online; the one that most recently completed a session with us; the main device; the rest. Presence is a hint, never authorization.
3. **Dial.** Try candidates one at a time with a per-device connect budget (3 seconds, 6 for a device reported online). The first device that completes the session handshake wins and the rest are cancelled. If every candidate fails, refetch the roster once and make a second pass within the same deadline before reporting the account unavailable.

iroh still turns an `EndpointId` into relay and direct addresses through the configured pkarr and DNS lookup. A presence report also carries the device's home relay URL, which the dialer adds to the `EndpointAddr` so a cold lookup can skip DNS.

**Prepared for several online devices.** The dial planner returns an ordered candidate list and a stagger interval. Version 1 uses an unlimited stagger, which dials one device at a time. Call ownership moves to the account: a call attempt has an account-level call ID and a set of per-device attempts, across the call slot in [slot.rs](../../rust/telepathy-core/src/internal/call/slot.rs), prompts in [prompts.rs](../../rust/telepathy-core/src/internal/directory/prompts.rs) and offer continuity in [continuity.rs](../../rust/telepathy-core/src/internal/directory/continuity.rs). In version 1 the set has one member. Phase 9 shortens the stagger and forks an offer to every device that answers, with the first acceptance winning. Messages reach every device from phase 5 onward, because outbox entries are per device even while calls pick one.

## Device linking

Linking follows Signal: the new device shows something, the main device scans or types it, the user confirms on the main device, and the new device receives a certificate and the account's state. The main device must be online for linking, unlinking and roster renewal, but not for ordinary use of linked devices.

### QR linking

1. The new device generates its endpoint key, signing key and device ID, runs an endpoint that accepts `telepathy/link/1`, and shows a QR code with its endpoint ID, home relay URL, a 16-byte invitation ID and a fresh 256-bit link secret.
2. The main device scans the code and dials that endpoint. QUIC already runs X25519MLKEM768, and the main device checks that `remote_id()` equals the endpoint ID in the code.
3. Both sides derive two confirmation keys with HKDF from the link secret over the TLS exporter, the mode (QR), the invitation ID, both endpoint IDs and both nonces, one key per direction. Each side sends an HMAC of the transcript under its own direction's key and checks the other's. A reflected MAC fails because the keys differ by direction. A 256-bit secret resists quantum search, so the link is authenticated as well as encrypted against a quantum attacker.
4. The new device sends an enrollment request: device name, platform, public keys and a signature over the transcript with its new signing key.
5. The main device shows the request. On confirmation it builds the exact certificate body, sends it, and receives the new device's possession signature over that body.
6. The main device signs roster `version + 1` and publishes it to the directory with compare-and-swap.
7. Only then does the main device send the link bundle: the account root public key, the certificate, the roster chain, the account sync key, contacts, groups and settings. From phase 5, history can follow, as an encrypted archive with a snapshot cursor that live messages merge into without duplicates.
8. Both devices record the invitation as used. If the connection breaks after step 6, the main device resumes the bundle only to the same device and endpoint.

The secret works once and expires after five minutes. This path needs no server, since the main device dials the new device through iroh.

### Typed pairing code

When scanning is awkward, the main device shows a code such as `42-velvet-crossbow-anchor`: a slot number for a `PairingRendezvous` Durable Object, and three words from a 2,048-word list (33 bits) as the password. The devices run CPace-Ristretto255-SHA512 through the slot with both roles, the slot ID and its generation in the CPace context, confirm the key in both directions, and exchange encrypted endpoint addresses. They then connect on `telepathy/link/1` and continue from step 3, with the CPace key in place of the link secret and the mode set to *code*. Each code allows exactly one attempt: the slot deletes itself after the first exchange, and both devices also discard the code locally after one attempt so a rendezvous that replays messages gets no second guess. A failed QR scan never silently switches to a code.

The confirmation screen says that pairing by code is protected against today's attackers and against recorded traffic of the link itself, but not against an active attacker with a quantum computer during pairing. The encrypted address exchange through the rendezvous is classical and reveals only endpoint IDs and relay URLs if broken later. A post-quantum PAKE replaces CPace once one is standardized.

### Unlinking and revocation

The main device removes a device by signing a roster that lists it under `revoked`, publishing it, and sending a new account sync key to the remaining devices over their pairwise sessions or mailboxes. Devices and contacts that learn of the roster apply [what a new roster does](#roster). The directory disables the device's mailbox, closes its WebSocket, removes its push token and voids its grants, retrying through a durable queue in the account object until each step is acknowledged. A linked device that unlinks itself sends a request to the main device and erases its keys. A revoked device keeps whatever it already decrypted.

### Recovery

The recovery phrase restores signing power. It does not restore message history, group root keys (which are random) or the old devices' keys.

1. The new device rebuilds the account root from the phrase and fetches the roster chain.
2. The user chooses which linked devices to keep. The old main device is always revoked.
3. The new device signs a roster with `authority_epoch + 1`, the next version, itself as `Main`, and every revoked device listed, and publishes it with compare-and-swap against the exact current head. The root signature is the only authorization the directory needs, so recovery works even if the old roster has expired.
4. It sends a new account sync key to the kept devices, which re-sync contacts and groups. A former device that wants back in enrolls again with a new device ID and keys.

**Visible misuse.** The main device announces every roster it publishes to its own devices through account sync. A device that sees a roster its main device did not announce, including one with a higher epoch, warns the user that the account key was used elsewhere. The intended response is a new account.

## Hosted services on Cloudflare

One Worker serves a versioned HTTPS API and routes to four SQLite-backed Durable Object classes. The Worker is written in Rust with `workers-rs` and shares `telepathy-protocol` with the clients, so encoding and verification have one implementation. Phase 0 measures Worker CPU for composite verification in WASM against Workers' native ML-DSA-65 WebCrypto support (behind the `webcrypto_modern_algorithms` flag), with RFC 10073 vectors as the gate, and picks one. The service lives in `services/cloud/` in this repository with its own Cargo workspace and Wrangler configuration.

| Durable Object | One per | Holds |
| --- | --- | --- |
| `AccountDirectory` | Account | The roster chain, device records, signed prekey bundles and claims, the grant generation, and presence leases kept in memory only. |
| `DeviceMailbox` | Device | Encrypted envelopes until acknowledged or expired, push token and a hibernating WebSocket. |
| `PairingRendezvous` | Pairing slot | One CPace exchange, deleted after use or expiry. |
| `GroupLog` | Group | The encrypted membership chain and its head digest. See [Groups](#groups). |

Every decision that must be atomic (roster compare-and-swap, prekey claim, mailbox quota, group log append) verifies signatures first, then rechecks the head and commits inside one SQLite transaction. Cloudflare acknowledges a write once three of five replicas in different data centers have it, and each object has one writer.

### API

| Route | Caller and behavior |
| --- | --- |
| `PUT /v1/accounts/{account}/roster` | Main device or recovery. Accepts a roster only if it verifies and directly extends the stored head. The first roster needs a creation stamp: proof of work on native, Turnstile on web. |
| `GET /v1/accounts/{account}/roster?since={version}` | Anyone who knows the account ID. Returns the head and the chain since a version. Responses are cacheable at the edge for five minutes, which keeps repeated lookups off the Durable Object. |
| `PUT /v1/accounts/{account}/devices/{device}/prekeys` | That device. Signed prekey bundle, idempotent by key ID. |
| `POST /v1/accounts/{account}/grants` | A device of the account. Mints delivery grants and introduction tokens, or bumps the grant generation to void them all. |
| `POST /v1/accounts/{account}/prekey-claims` | A sender with a grant. Atomically claims one one-time prekey for each requested device, or returns the last-resort key. |
| `GET /v1/accounts/{account}/presence` | A sender with a grant. Returns *online* or *unknown* per device, with its relay URL hint. |
| `POST /v1/mail/deposits` | A sender with grants. Batches of envelopes for several mailboxes. The sender is not identified. |
| `POST /v1/mail/introductions` | A sender with an introduction token or a signed request. A small, rate-limited first message to an account that has not given the sender a grant. |
| `POST /v1/mailboxes/{handle}/sync` | The mailbox's device. Acknowledges delivered IDs, fetches the next page, renews its presence lease and gets a one-use WebSocket ticket. |
| `GET /v1/mailboxes/{handle}/events` | The mailbox's device. Hibernating WebSocket that sends a *mail available* hint. |
| `PUT /v1/mailboxes/{handle}/push` | The mailbox's device. Sets or clears its APNs or FCM token. |
| `POST /v1/pairing`, `/v1/pairing/{slot}` | Two unlinked devices running CPace. |
| `GET`, `PUT /v1/groups/{group}/log` | Group members with a group grant fetch the chain; admins append. |

**Request authentication.** A device signs the audience, method, path, canonical query, body digest, its account and device IDs, certificate serial, a timestamp and a request ID. The account object checks that the device is active in the current roster, allows two minutes of skew and records request IDs for that window. Idempotency uses a separate, stable operation ID. A mailbox accepts reads and acknowledgements only with a short-lived authorization that the account object issues for one request, so a revoked device loses access as soon as revocation commits.

### Delivery grants

A delivery grant lets a sender use one account's mailboxes and prekeys without telling the service who the sender is.

- A recipient device asks its `AccountDirectory` to mint a grant for a contact. The grant names the account, the operations (deposit, claim, presence), an expiry, a quota class and the account's current grant generation, and carries a MAC under a key derived from a Worker secret and the account ID. Any Durable Object can check it without a lookup.
- The recipient sends the grant and its devices' mailbox handles to the contact inside an authenticated session or encrypted message. Grants are per contact and per account, so a newly linked device needs no new grants, only its handle sent to contacts. Group members receive grants from each other the same way.
- Bumping the grant generation voids every grant for the account; contacts with open sessions receive fresh ones automatically. Mailboxes enforce per-grant rate and size limits in the same transaction that admits mail.
- A compact contact card carries an introduction token: a one-use grant that allows one introduction message. Without a token, a sender can still introduce itself with a request signed by its device key, which reveals the sender's account to the service and is limited to five per sender per day and twenty per recipient per day. The recipient accepts or ignores the introduction as a contact request.

### Budget and limits

The free plan allows 100,000 Worker requests, 100,000 Durable Object requests and 100,000 SQLite row writes per day across the account. Planning modeled about 160 row writes per daily active account per day, seven per mailbox envelope, which puts the free ceiling near 625 daily active accounts. A pilot should cap at 350–400. Roster lookups must not scale with contacts per hour: they are served from the edge cache and refresh at most daily for contacts with sessions, as above. The paid plan ($5 a month base) is estimated at about $6 a month for 10,000 daily active accounts and $480 for 100,000, mostly SQLite writes. Every phase that adds a route reports measured Worker requests, DO requests, rows read and written, CPU and DO duration per operation against these figures, and the schema aims for four or fewer row writes per envelope.

Mailbox limits for version 1: 32 KiB per inline envelope, 2,000 envelopes or 16 MiB pending per device, seven days retention, acknowledgement only after the recipient has committed, and a short tombstone so a retried deposit is not delivered twice. Phase 0 checks that the largest first message, with a certificate, prekey encapsulations and an attachment reference, fits in 32 KiB.

### Outages

If the service is unreachable, established contacts keep working: rosters are cached, iroh discovery and relays are separate infrastructure, and the outbox holds mail until the mailbox returns. New contacts and accounts whose cached roster has expired cannot be reached until it does. Presence leases disappear when an object is evicted, so presence is often *unknown* and the dial order falls back to history. Operators can restore a Durable Object to a point in time; a restore can roll back rosters and resurrect mail, so clients' stored roster heads and message deduplication are what keep a restore safe.

## Persistent messaging

Chat today is a frame on the call's control stream, kept in memory by Flutter and lost when the call ends. Persistent messaging moves conversations into Rust with their own storage, delivery and API.

**Storage.** Each account on an install has one encrypted database owned by Rust. Native builds use SQLite with SQLCipher, keyed by a random key that Flutter keeps in platform secure storage and passes to Rust at startup. The CLI reads its key from a file or environment variable. The web client stores encrypted records in IndexedDB under a non-extractable WebCrypto key, keeps 30 days of history by default, can turn history off, and serializes writes across tabs with a Web Lock. The store holds accounts, contacts, rosters, groups, conversations, messages, the outbox, receipts and ratchet state, replacing profile, contact and room storage in [profiles_controller.dart](../../lib/controllers/profiles_controller.dart) and app startup in [main.dart](../../lib/main.dart).

**Messages.** A message has a random 128-bit ID chosen once by the sending device, a conversation ID, the author account and device, a per-device sequence number, a Lamport time, a wall-clock timestamp, and a body: text, attachment references, edits, reactions or receipts. Messages deduplicate on (conversation, authenticated author device, message ID); the same key with different content is rejected and reported. Conversations order messages by (Lamport time, author device, message ID) and accept late arrivals.

**Delivery.** Sending commits the message and one outbox entry per target device in one transaction. A message goes directly over an authenticated session when one is open or opens within the dial budget, and through the mailbox otherwise. Direct delivery needs no extra encryption: an iroh connection already encrypts end to end between the two devices, and relays only forward packets. The recipient commits the message, its deduplication record and its receipt in one transaction before acknowledging. States shown to the user are *queued*, *sent* (accepted by the mailbox), *delivered* (committed by at least one device of the recipient) and, if enabled, *read*. Mailbox deletion and delivery receipts are separate: the mailbox forgets an envelope when the device acknowledges it, and the sender learns of delivery from an end-to-end receipt.

**Mailbox encryption** (*default, pending confirmation*). Each envelope is encrypted end to end for one recipient device. Its outer form is the mailbox handle, a delivery ID and an opaque body. Inside the body:

1. *Routing header.* Either an initial-message header, naming the recipient's signed prekey and one-time or last-resort prekey IDs and carrying the X-Wing ciphertexts, or a session tag. Session tags are HMACs of a per-session key over a counter window, so the recipient finds the session in one lookup and an observer cannot link messages.
2. *First message.* The sender encapsulates with X-Wing to the recipient device's signed medium-term prekey and to its one-time prekey (or last-resort prekey), and derives the session root with HKDF over both secrets and a transcript of both certified identities, the suite, both roles, the prekey IDs and types, and the ciphertexts. The encrypted payload carries the sender's certificate and a signature over that transcript and a commitment to the first payload. The recipient checks that the sender device is active in a current roster and that its account may message this account before it commits the session or consumes a one-time key.
3. *Ratchet.* A Double Ratchet with X25519 steps, plus X-Wing steps: a device includes a fresh X-Wing public key in a message when it has none outstanding and at most every 50 messages, the peer encapsulates to it in its next message, and both mix the secret into the root key, confirmed by the next authenticated message. Healing against a quantum attacker needs traffic in both directions; one-way traffic or a compromised static prekey cannot heal on its own. Skipped message keys are capped at 1,000 per session.
4. *Edges.* Last-resort prekeys keep a replay cache of (prekey ID, ciphertext hash) for their lifetime plus seven days, and have weaker forward secrecy than one-time prekeys. If both devices start a session at once, both sessions stay usable and the one started by the lower device ID becomes primary, as in Sesame. Sending persists the ratchet advance and the exact ciphertext before upload, so a retry resends the same bytes. A message that arrives both directly and from the mailbox still advances the ratchet once.

This protocol is Telepathy's own construction. It needs an independent cryptographic review of the written specification before implementation starts, and tests under loss, reordering and simulated key compromise before release.

**Own devices.** A message is also sent to the sender's other devices, so every device shows both sides of a conversation. Contacts, nicknames, groups and read positions travel as account sync events, signed by the sending device and encrypted under the account sync key. Each contact entry is a last-writer-wins register ordered by hybrid logical clock and device ID; clocks more than five minutes in the future are clamped, and deletions keep tombstones for 90 days. Trust pins (root keys, roster heads) and group membership are never last-writer-wins: they come only from signed rosters and group chains.

**Attachments.** Attachments up to the inline limit travel in the envelope; the current admission check in [chat.rs](../../rust/telepathy-core/src/internal/call/chat.rs) becomes an encrypted-size limit. Larger ones are encrypted once, uploaded to R2 through a short-lived presigned URL, and referenced with their key and hash in each device's envelope. R2 support comes after inline delivery works.

## Groups

A group replaces today's room, whose identity is an XOR of hashes of its members' endpoint keys ([registry.rs](../../rust/telepathy-core/src/internal/room/registry.rs)). A group has its own key, so two groups with the same members are different groups, and a group stays the same group when its members change.

**Identity and authority.** The creator's main device generates the group root key and writes the genesis record: root public key, a random 32-byte nonce, creator account and creation time. `GroupId = SHA-256("telepathy/group-id/v1" ‖ genesis)`. The root key signs only admin grants, grant revocations and root rotation, and stays on the creator's main device. Admins act through grants: a root-signed record naming an admin account. Any current device of an admin account signs ordinary changes with its device key.

**Membership chain.** Changes are records chained by hash: add or remove an account, grant or revoke admin, rename and rotate the root. Each has a sequence number, the previous head digest, the signer's certificate and the signer account's roster version and digest. Members verify the chain from genesis: each record's signer must hold an admin grant not revoked earlier in the chain, and its device must be active in the referenced roster, which must not be older than a roster for that account referenced by an earlier record. Each change of members starts a new membership epoch; renames do not. Records are encrypted under a group log key that members hold, so the service stores ciphertext and a head digest and does not learn membership.

**Ordering.** `GroupLog` accepts a record only if it extends the current head, so honest admins never fork the group. An admin whose append loses the race fetches the new head, re-applies its change on top and signs again. Members pin the newest head they have verified, and every group message carries the head digest, so members compare heads as they talk. Two valid records at the same sequence mean a misbehaving or restored service; clients stop sending in that group, report the conflict, and recover by having an admin re-sign a successor of the fork that every member can verify. If the service is down, membership changes wait while messages to the current members still flow.

**Messages and calls.** A group message is one logical message fanned out to every device of every member at the current head, through the direct and mailbox paths, with the group ID and head digest inside the encryption. When a member learns of a removal, it cancels outbox entries and media streams for the removed account, buffers messages that reference a head it has not seen until it fetches the chain, and rejects messages that reference a head older than one it has verified, showing the sender's rejected messages so they can resend. A new member sees history from their join onward. A group call is a call scoped to the group ID and head, with its own call ID; room admission checks current membership instead of the member hash. Version 1 limits groups to 32 member devices. MLS is evaluated in phase 9 if larger groups are needed.

## Delivery phases

Each phase ends with the app working end to end, even where a later phase replaces part of it. Phases 1 and 2 run without Cloudflare, so the identity and handshake work can be tested with the current system test topology. From phase 3 the system test topology runs `workerd` with the real Worker build. The web client cannot create an account, so it is unusable between phases 1 and 4; no compatibility is needed, so this is acceptable.

### 0. Protocol specification and crypto foundation

- Confirm the *default* decisions.
- Write `docs/protocol/` with exact encodings, contexts, transcripts, state machines and test vectors for certificates, rosters, the session handshake, linking, grants, envelopes and the group chain.
- Create `rust/telepathy-protocol` with the suite, canonical encoding, the RFC 10073 adapter, X-Wing, HKDF derivations and BIP-39 phrases. No networking or storage; it builds for native, browser WASM and the Worker target.
- Check RFC 10073, FIPS 204 and X-Wing vectors, and cross-check the composite adapter against a second ML-DSA implementation. Fuzz every decoder.
- Measure keygen, sign and verify in release builds on desktop, Android, iOS, a browser and a deployed Worker, with malformed and maximum-size inputs. Choose native ML-DSA or WASM in the Worker based on p99 CPU against the 10 ms free plan limit.
- Send the mailbox encryption specification for independent review, so the review runs in parallel with phases 1–5.

**Exit.** Vectors pass on all targets, malformed sizes and encodings are rejected, and benchmarks are recorded in this plan.

### 1. Accounts, devices and local storage

- Add the Rust account store (SQLCipher on native, IndexedDB on web) with one database per account, and move accounts, contacts and settings out of Flutter preferences.
- Create an account on a native device: seed, recovery phrase screen, account root, the main device's own certificate and roster version 1. Restoring a phrase rebuilds the account locally; full recovery against the directory lands in phase 4.
- Replace `Profile` and `ProfilesController` with accounts, keeping several accounts per install and the prepared identity switch, now switching accounts. Fence callbacks so events from the previous account, including video state, are dropped after a switch. Delete `set_identity(Vec<u8>)`, `generateKeys` and Peer ID validation.
- Replace `Contact` with account contacts: account ID, pinned root key, cached roster, nickname and volume. Add full contact cards as QR codes and links, and safety numbers.
- Update the CLI (`create_account`, `restore_account`, `export_contact_card`, `add_contact` with a card) and the system test variables from `peer_id` to `account_id` and `contact_card`.

**Exit.** Creating, restoring, switching and deleting accounts works on native platforms. Contacts survive restart. Tests cover a corrupt phrase, a wrong-checksum phrase, two accounts on one install and a missing secure storage key.

### 2. Authenticated sessions

- Switch to `telepathy/session/3` and add the handshake to all three connection paths before candidate handoff and `initialize_session`. Remove the `remote_id()` contact lookup in [connect.rs](../../rust/telepathy-core/src/internal/session/connect.rs) and the placeholder room contact in [bootstrap.rs](../../rust/telepathy-core/src/internal/session/bootstrap.rs). Add the accept limits to the manager iteration.
- Add privileges to sessions and check them in negotiation.
- Index sessions by account in the directory, keep glare on endpoint keys, and add account-level call IDs with a one-member set of device attempts.
- Exchange newer rosters during the handshake and revalidate sessions when a roster changes or expires.
- Until phase 8, rooms hash member account IDs instead of endpoint keys, and admission requires that a room member also be a contact of the user or a room the user joined. Until phase 3, accounts resolve from full contact cards and peers.

**Exit.** Integration tests admit a valid pair in both directions and reject a wrong account, a certificate for another endpoint, a revoked device, an expired roster, a rolled-back roster, a forked roster, one bad signature component, a stripped suite, a reflected role, a proof replayed on another connection, an unknown account (with no directory request made), an oversized frame, a stalled handshake and a flood of handshakes. A group-only peer cannot place a direct call. Existing glare, room and call race tests pass with account contacts. A system test calls between two accounts.

### 3. Directory service and account resolution

- Build the Worker, `AccountDirectory`, request authentication, grants, and the roster, presence and creation routes, with edge caching for roster reads. Add `workerd` to the system test topology and a Wrangler deployment job.
- Add the directory client, the roster cache and refresh policy, presence leases and the dial planner.
- Report account-level states to Flutter: resolving, dialing a device, connected to a device, unavailable, roster expired, roster conflict.

**Exit.** System tests cover a contact added by account ID alone, a directory that is unreachable while a cached roster is valid, a conflicting roster and directory rejection of a stale or forged roster. Measured requests, rows and CPU per route are recorded. Failover to a second device is tested in phase 4, once accounts can have two devices.

### 4. Device linking and recovery

- Build `telepathy/link/1`, QR linking, enrollment with the possession signature, the link bundle and resumption.
- Build `PairingRendezvous` and typed codes.
- Add unlinking, self-unlink, revocation with retried mailbox shutdown, account sync key rotation, roster renewal and expiry warnings, and full recovery with the authority epoch and the alert for unannounced rosters.
- Add linked device management to settings and the web client's linked-only setup.

**Exit.** System tests link a desktop and a web client to a main device, dial the account and reach the linked device when the main device is offline, revoke the linked device and observe its sessions closing, recover the account on a new device and see the old main rejected, and reject a reused or expired link secret, a reflected MAC and a wrong code with no second attempt. A web client cannot create an account or become main.

### 5. Persistent 1:1 messages over direct sessions

- Add conversations, messages, per-device outbox entries, receipts and the message API in Rust, independent of calls. Remove the chat path through the call port and `ProtocolMessage::Chat`, and define stream dispatch so the message stream, control stream and video streams coexist on one session.
- Add own-device sync between online devices, and history transfer during linking.
- Rewrite `ChatController` and the chat widgets to read conversations from Rust. Add CLI commands and events for messages.

**Exit.** Messages persist across restarts and calls. Tests cover a crash before and after acknowledgement, a lost acknowledgement, duplicate and reordered delivery, conflicting content under one ID, a recipient offline (queued until a session opens), a message from one device appearing on the sender's other device, two browser tabs, and history transfer merging with live messages without duplicates.

### 6. Mailbox and offline delivery

- Build `DeviceMailbox`, deposits, introductions, sync, acknowledgement, expiry and the hibernating WebSocket. Build prekeys and claims in `AccountDirectory`.
- Implement the reviewed mailbox encryption protocol.
- Fan out to every device of the recipient and the sender's other devices. Move account sync to the mailbox. Add R2 attachments after inline delivery is stable.

**Exit.** A recipient device that has uploaded prekeys goes offline; a sender who has never had a session with it deposits a first message and goes offline; the recipient comes back, and later the sender sees *delivered*. Tests cover prekey exhaustion and last resort, two senders claiming at once, simultaneous session starts, partial fan-out and retry, a revoked recipient device, a full mailbox, expiry, a replayed envelope, a message arriving both directly and from the mailbox, crashes around ratchet persistence, loss and reordering, and compromise recovery. The pilot runs on the free plan with a cap of 400 daily active accounts.

### 7. Mobile push

- Register FCM on Android and FCM with APNs forwarding on iOS, with tokens stored in the mailbox.
- The mailbox sends a coalesced silent wakeup when mail stays unacknowledged past a short delay, and an incoming-call wakeup when a call targets a device without a session. Notifications carry no content.

**Exit.** Backgrounded iOS and Android devices receive messages and calls in staged tests, including Doze. An iOS app that the user force-quit receives nothing until opened, then catches up on all queued mail.

### 8. Groups

- Build group genesis, the membership chain, invites, admin grants, `GroupLog` and head handling.
- Group messages through fan-out, and group calls in place of rooms. Remove member-hash rooms, room details sharing and the Flutter room model, and update the room handshake to check membership at the current head.

**Exit.** Tests cover creating, inviting, removing and renaming; two admins changing membership at once without a fork; a revoked admin's change rejected; a removed member's late message rejected and shown to its sender; a new member without old history; a revoked device dropped from fan-out; a service restore that forks the chain; and a three-member group call. The room system tests become group scenarios.

### 9. Several online devices and scale (follow-up)

- Stagger dials and ring every reachable device under one call ID, with one winner and cancels to the rest. Test two devices accepting at once, a late cancel and a sibling disconnecting without losing the winner. Move an active call between one's own devices.
- Measure group fan-out cost and evaluate MLS with a hybrid suite and `GroupLog` as its ordering service.
- Revisit a post-quantum PAKE for typed codes, key transparency for rosters and deniable authentication.

## Code that changes

| Area | Change |
| --- | --- |
| `rust/telepathy-protocol` (new) | Suite, encoding, signed objects, transcripts, envelopes. |
| `services/cloud` (new) | Worker and Durable Objects. |
| [runtime/endpoint.rs](../../rust/telepathy-core/src/internal/runtime/endpoint.rs), [runtime/intent.rs](../../rust/telepathy-core/src/internal/runtime/intent.rs) | The device endpoint key comes from the account store; desired runtime holds an account; two ALPNs. |
| [runtime/manager/iteration.rs](../../rust/telepathy-core/src/internal/runtime/manager/iteration.rs) | Accept limits before spawning workers. |
| [runtime/peer_crypto](../../rust/telepathy-core/src/internal/runtime/peer_crypto/mod.rs) | Unchanged policy, applied to both ALPNs. |
| [session/connect.rs](../../rust/telepathy-core/src/internal/session/connect.rs), [session/bootstrap.rs](../../rust/telepathy-core/src/internal/session/bootstrap.rs), [session/idle.rs](../../rust/telepathy-core/src/internal/session/idle.rs) | Handshake before admission, account resolution, the dial planner and stream dispatch. |
| [session/negotiation](../../rust/telepathy-core/src/internal/session/negotiation/mod.rs) | Privilege checks; account-level call IDs. |
| [directory](../../rust/telepathy-core/src/internal/directory/mod.rs), [call/slot.rs](../../rust/telepathy-core/src/internal/call/slot.rs) | Account index over device sessions, aggregated availability, account call ownership with per-device attempts. |
| [messages.rs](../../rust/telepathy-core/src/internal/messages.rs) | Handshake and message stream frames; `Chat` removed. |
| [call/chat.rs](../../rust/telepathy-core/src/internal/call/chat.rs), call controller | Chat leaves the call. |
| [room](../../rust/telepathy-core/src/internal/room/mod.rs) | Account-ID hash in phase 2, groups in phase 8. |
| [types.rs](../../rust/telepathy-core/src/types.rs), [flutter.rs](../../rust/telepathy-core/src/flutter.rs), [native.rs](../../rust/telepathy-core/src/native.rs) | Accounts, contacts, devices, conversations and groups across FRB and the native API. Regenerate bindings with the frb-bindings skill. |
| `rust/telepathy-cli` and [CLI.md](../CLI.md) | Account, linking, message and group commands and events. |
| [main.dart](../../lib/main.dart), `lib/models`, `lib/controllers`, settings, contacts, chat and room widgets | Startup, accounts, linked devices, contact cards, persistent chat and groups. |
| `system-tests` | `workerd` service, account variables, linking, offline mail and group scenarios. |

## New concepts

Added to [CONCEPTS.md](../CONCEPTS.md) as each phase lands: Account, Account ID, Recovery Phrase, Main Device, Linked Device, Device Certificate, Roster, Authority Epoch, Contact Card, Safety Number, Session Authentication, Session Privileges, Dial Plan, Presence Hint, Delivery Grant, Introduction, Mailbox, Outbox, Conversation, Account Sync, Group, Group ID, Membership Chain, Membership Epoch. Peer ID, Room, Room Details and Room Generation are removed when their phases land.

## Risks

| Risk | Mitigation |
| --- | --- |
| Post-quantum crates are young and unaudited | Vectors, a second implementation in tests, fuzzing, one internal interface to swap providers, and review before phase 6. |
| Telepathy's own mailbox protocol has a flaw | Independent review of a written specification before code, compromise tests, and a suite ID that allows replacement. |
| Free plan limits | Edge-cached roster reads, a capped pilot, measured cost per operation in every phase, and the $5 plan before limits are near. |
| Main device offline for weeks | Weekly renewal, warnings and a 60-day roster lifetime. Contacts lose reach to the account until it returns. |
| Seed theft | Documented limit, alerts on unannounced rosters, and a new account as the response. |
| Composite signatures are slow on low-end phones or in the browser | Certificate caching by digest, phase 0 benchmarks, and `aws-lc-rs` on native if needed. |
| iOS background limits | Push tests on real devices; mail stays queued until the app runs. |
| Group membership races | `GroupLog` compare-and-swap with rebasing, head digests on every message, fork detection and recovery. |

## Research

Planning research is summarized here.

- Signal: [device linking and history transfer](https://signal.org/blog/a-synchronized-start-for-linked-devices/), [Sesame](https://signal.org/docs/specifications/sesame/), [PQXDH](https://signal.org/docs/specifications/pqxdh/), [SPQR](https://signal.org/blog/spqr/).
- [WhatsApp security whitepaper](https://www.whatsapp.com/security/WhatsApp-Security-Whitepaper.pdf): companion device certificates and signed device lists. [Matrix cross-signing](https://spec.matrix.org/latest/client-server-api/#cross-signing). [Keybase per-user keys](https://book.keybase.io/docs/teams/puk).
- [RFC 10073](https://www.rfc-editor.org/rfc/rfc10073.html) composite ML-DSA, [FIPS 204](https://doi.org/10.6028/NIST.FIPS.204), [X-Wing](https://datatracker.ietf.org/doc/html/draft-connolly-cfrg-xwing-kem-11), [CPace](https://datatracker.ietf.org/doc/draft-irtf-cfrg-cpace/).
- iroh: [connection exporter](https://docs.rs/iroh/1.6.0/iroh/endpoint/struct.Connection.html#method.export_keying_material), [address lookup](https://docs.iroh.computer/connecting/dns-address-lookup), [pkarr packet limits](https://docs.rs/iroh-dns/1.7.0/iroh_dns/pkarr/struct.SignedPacket.html). A pkarr packet cannot hold a composite signature, so the directory is authoritative and pkarr stays an address lookup.
- Cloudflare: [Durable Objects limits](https://developers.cloudflare.com/durable-objects/platform/limits/) and [pricing](https://developers.cloudflare.com/durable-objects/platform/pricing/), [WebSocket hibernation](https://developers.cloudflare.com/durable-objects/best-practices/websockets/), [ML-DSA in Workers](https://blog.cloudflare.com/workers-ml-kem-ml-dsa-support/).
- Groups: [RFC 9420](https://www.rfc-editor.org/rfc/rfc9420.html), [MLS PQ suites](https://datatracker.ietf.org/doc/draft-ietf-mls-pq-ciphersuites/), [p2panda access control](https://p2panda.org/2025/07/28/access-control.html).

