---
title: "feat: Post-quantum account identity, linked devices, persistent messages and rooms"
type: feat
status: proposed
date: 2026-12-18
---

# Post-quantum account identity, linked devices, persistent messages and rooms

**Replace the Peer ID with an account.** A user owns one hybrid post-quantum account key. It lives on their main device, can be restored from a recovery phrase, and signs a certificate for every device. Each device generates its own iroh endpoint key and its own hybrid signing key. A contact is an account, and Telepathy resolves it to a signed list of devices, picks one that is likely online and dials it. Before a session carries anything, both devices prove their account and device identity with hybrid signatures bound to that QUIC connection.

The same identity layer then carries persistent 1:1 messages, a store-and-forward mailbox for recipients who are offline, Signal-style linking of new devices by QR code, and rooms that become persistent groups whose identity comes from their own key instead of their member list, encrypted with MLS. Cloudflare Workers and Durable Objects hold what peers cannot: signed device lists, per-device mailboxes and an ordered message log for each room. The services can withhold or delay data, but they cannot forge an identity, read a message or learn who sent it. Calls and messages between online devices keep using iroh.

No backward compatibility or migration is required. The new session protocol takes a new ALPN, existing profiles, contacts and rooms are discarded, and old clients cannot talk to new ones.

See the [domain glossary](../CONCEPTS.md) for current terms. [New concepts](#new-concepts) lists the terms this plan adds; each phase adds its terms to the glossary when it lands.

## Decisions

These were settled with the project owner during planning.

| Topic | Decision |
| --- | --- |
| Account and device keys | The account root key certifies keys that each device generates itself. Only the main device holds the account secret. A lost or stolen linked device is revoked without rotating the account. |
| Device authority | Only the main device links, revokes and renews devices, as in Signal. There is no transfer flow. Restoring the recovery phrase on a new device makes that device the main device. |
| Account recovery | A 24-word recovery phrase encodes the 256-bit account seed. It restores signing power over the account, not history. |
| Hosted services | Accepted, built on Cloudflare Workers and Durable Objects, designed for low cost, high reliability and global distribution. The free plan is the target for a pilot. |
| Offline delivery | A store-and-forward mailbox on Cloudflare, one per device. |
| Accounts per install | Several accounts per install, one active at a time, replacing today's profiles. |
| Web client | A linked device only, with limited or optional local history. It can never be a main device. |
| 1:1 message encryption | Telepathy's own hybrid-authenticated prekey handshake and a ratchet with periodic X-Wing steps, used only for mailbox delivery. libsignal is AGPL-3.0 and Telepathy is MIT, so it is not an option without relicensing. |
| Room encryption | MLS from the start, one leaf per device, with a Cloudflare Durable Object per room ordering commits and messages. |
| Linking | QR codes only, which give post-quantum authentication. Typed codes wait for a standardized post-quantum PAKE. |
| Contact handles | Account IDs, contact QR codes and links. No usernames. |
| Rooms | Rooms keep their name and become persistent groups: a room has its own cryptographic identity, owns its message history and can start room calls. Member-derived room identity goes away. |
| Mobile push | APNs and FCM wakeups ship as their own phase after the mailbox. |

## Goals and limits

The plan must deliver:

1. Post-quantum authentication of accounts and devices, in addition to the hybrid key exchange that PR #123 already requires on every peer connection.
2. Linking a new device from the main device by QR code, with optional history transfer.
3. Resolving a contact's account to its devices, choosing one that is likely online and dialing it. The data structures already hold several devices per account, so ringing several devices at once is a later change and not a redesign.
4. Persistent 1:1 messages that do not depend on a call, delivered directly when possible and through the mailbox otherwise.
5. Rooms that are persistent groups with their own cryptographic identity, MLS encryption, persistent messages and room calls.

The design accepts these limits and states them in the product:

- **The seed is the account.** Whoever holds the account seed, through the main device or the phrase, has the same power as the owner. Recovery after loss works. After suspected theft or exposure of the seed, the user creates a new account and contacts re-verify. Devices alert when a roster appears that the main device did not announce (see [Recovery](#recovery)), which makes misuse visible without preventing it.
- **The directory can withhold updates.** It cannot forge a roster, but it can serve an older one until that roster expires. The roster lifetime bounds how long a revocation can be hidden from a contact who learns nothing newer from any other source.
- **Hybrid signatures are transferable.** A signed handshake or initial message proves who sent it. Signal-style deniability would need a different protocol and is not a goal.
- **Cloudflare sees traffic metadata.** It sees IP addresses, timing, sizes, which mailbox a request touches and which mailboxes one deposit request fans out to. Rosters are public by account ID and reveal how many devices an account has. Each room's log reveals how many devices read it, when messages arrive and which mailboxes it wakes. It does not see message contents, sender identities on delivered mail, contact lists, which accounts own a mailbox, or which accounts are in a room.
- **MLS messages carry ML-DSA-44 signatures only.** No MLS suite has hybrid signatures yet. Room membership is still bound to hybrid device certificates, but the per-message signature inside a room has no classical component. See [Rooms](#rooms).

## Cryptographic suite

All new signatures use **RFC 10073 composite ML-DSA-65 + Ed25519** (`id-MLDSA65-Ed25519-SHA512`) with Telepathy-specific context strings. Both components must verify. Telepathy encodes composite keys and signatures in the RFC's raw form inside its own canonical objects, with no X.509.

| Purpose | Primitive | Notes |
| --- | --- | --- |
| Account root, device signing and room root keys | Composite ML-DSA-65 + Ed25519 | Public key 1,984 B, signature 3,373 B. |
| Asynchronous key agreement (prekeys, ratchet steps) | X-Wing (X25519 + ML-KEM-768) as a bare KEM, combined with HKDF | One pinned X-Wing draft revision, recorded in the suite ID and tested against its vectors. |
| Live transport | iroh QUIC with X25519MLKEM768, enforced by `peer_crypto` | Unchanged from PR #123. iroh's own endpoint authentication stays Ed25519. |
| Hashes, KDF and MAC | SHA-256 and SHA-512, HKDF, HMAC-SHA-256 | Available natively in Workers WebCrypto. |
| Symmetric encryption | ChaCha20-Poly1305 | Per-writer nonce spaces. |
| Room encryption | MLS suite `MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44` from draft-ietf-mls-pq-ciphersuites | Hybrid KEM, ML-DSA-44 leaf signatures. See [Rooms](#rooms). |

**Crate choices for phase 0.** Start with RustCrypto `ml-dsa` and `ed25519-dalek` (already in the lock through iroh) behind a small RFC 10073 adapter, and cross-check against `libcrux-ml-dsa` and the RFC's test vectors, including vectors with a non-empty ML-DSA context. Use `x-wing` for X-Wing and OpenMLS 0.10 with the `draft-ietf-mls-pq-ciphersuites` feature for rooms; both its RustCrypto and libcrux providers implement the chosen suite. Planning research compiled these for native and `wasm32-unknown-unknown`; nothing has run in a browser yet. None of the pure-Rust post-quantum crates has an independent audit, so the suite sits behind one internal interface that can switch to `aws-lc-rs` on native or WebCrypto in the Worker.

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
| MLS key packages | Randomly on each device | That device | One-use MLS key packages and a last-resort package, published to the directory so the device can be added to rooms while offline. |
| Room root key | Randomly at room creation | The creator's main device | Signs the room genesis, admin set changes and root rotation only. |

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

**What a new roster does.** Learning a newer roster or reaching a roster's expiry revalidates everything that depends on it: open sessions with that account's devices, live calls, queued outbox entries, mailbox sessions and room leaves. A session whose peer device is no longer active closes, a call with it ends, and queued mail for it is cancelled. An expired roster blocks new sessions and mailbox sends to that account until a fresh one arrives; existing sessions close as well. This makes the 60-day lifetime a real bound on hidden revocations.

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
2. Look up the claimed account ID in local policy: a contact, a member of a room the user belongs to, or one of the local account's own devices. If it is none of these, reject generically, before any directory request, signature verification or signing.
3. Check that the certificate's `endpoint_id` equals `connection.remote_id()`, that the certificate chains to the pinned root, and that the device is active in a current roster at least as new as the cached one, fetching the roster only for an allowed account.
4. Verify both signature components, then sign.
5. After the dialer's signature verifies, recompute privileges, since a roster exchanged during the handshake may have changed them.

The dialer runs the same checks against the account it meant to reach.

**Privileges.** Admission returns a set: *contact* (direct calls and 1:1 messages), *room member* for specific room IDs (room calls for those rooms only), and *own device* (account sync and, for the main device, device management). A peer that is only a room member cannot place a direct call by leaving out the room context; today's room-hash check in [incoming.rs](../../rust/telepathy-core/src/internal/session/negotiation/incoming.rs) falls through to a direct call, so negotiation must check the privilege first.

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

Linking follows Signal: the new device shows a QR code, the main device scans it, the user confirms on the main device, and the new device receives a certificate and the account's state. The main device must be online for linking, unlinking and roster renewal, but not for ordinary use of linked devices.

### QR linking

1. The new device generates its endpoint key, signing key and device ID, runs an endpoint that accepts `telepathy/link/1`, and shows a QR code with its endpoint ID, home relay URL, a 16-byte invitation ID and a fresh 256-bit link secret.
2. The main device scans the code and dials that endpoint. QUIC already runs X25519MLKEM768, and the main device checks that `remote_id()` equals the endpoint ID in the code.
3. Both sides derive two confirmation keys with HKDF from the link secret over the TLS exporter, the mode (QR), the invitation ID, both endpoint IDs and both nonces, one key per direction. Each side sends an HMAC of the transcript under its own direction's key and checks the other's. A reflected MAC fails because the keys differ by direction. A 256-bit secret resists quantum search, so the link is authenticated as well as encrypted against a quantum attacker.
4. The new device sends an enrollment request: device name, platform, public keys and a signature over the transcript with its new signing key.
5. The main device shows the request. On confirmation it builds the exact certificate body, sends it, and receives the new device's possession signature over that body.
6. The main device signs roster `version + 1` and publishes it to the directory with compare-and-swap.
7. Only then does the main device send the link bundle: the account root public key, the certificate, the roster chain, the account sync key, contacts, rooms and settings. From phase 5, history can follow, as an encrypted archive with a snapshot cursor that live messages merge into without duplicates.
8. Both devices record the invitation as used. If the connection breaks after step 6, the main device resumes the bundle only to the same device and endpoint.

The secret works once and expires after five minutes. This path needs no server, since the main device dials the new device through iroh.

### Typed codes

Version 1 links by QR code only. A typed code would need a PAKE, and the standardized ones (CPace, SPAKE2) are classical, so a quantum attacker active during pairing could impersonate either side. Typed codes return once a post-quantum PAKE is standardized; phase 9 tracks this.

### Unlinking and revocation

The main device removes a device by signing a roster that lists it under `revoked`, publishing it, and sending a new account sync key to the remaining devices over their pairwise sessions or mailboxes. The account's other devices remove the revoked device's leaf from every room. Devices and contacts that learn of the roster apply [what a new roster does](#roster). The directory disables the device's mailbox, closes its WebSocket, removes its push token and voids its grants, retrying through a durable queue in the account object until each step is acknowledged. A linked device that unlinks itself sends a request to the main device and erases its keys. A revoked device keeps whatever it already decrypted.

### Recovery

The recovery phrase restores signing power. It does not restore message history, room root keys (which are random) or the old devices' keys.

1. The new device rebuilds the account root from the phrase and fetches the roster chain.
2. The user chooses which linked devices to keep. The old main device is always revoked.
3. The new device signs a roster with `authority_epoch + 1`, the next version, itself as `Main`, and every revoked device listed, and publishes it with compare-and-swap against the exact current head. The root signature is the only authorization the directory needs, so recovery works even if the old roster has expired.
4. It sends a new account sync key to the kept devices, which re-sync contacts and rooms. The new device rejoins each room through an external commit. A former device that wants back in enrolls again with a new device ID and keys.

**Visible misuse.** The main device announces every roster it publishes to its own devices through account sync. A device that sees a roster its main device did not announce, including one with a higher epoch, warns the user that the account key was used elsewhere. The intended response is a new account.

## Hosted services on Cloudflare

One Worker serves a versioned HTTPS API and routes to three SQLite-backed Durable Object classes. The Worker is written in Rust with `workers-rs` and shares `telepathy-protocol` with the clients, so encoding and verification have one implementation. Phase 0 measures Worker CPU for composite verification in WASM against Workers' native ML-DSA-65 WebCrypto support (behind the `webcrypto_modern_algorithms` flag), with RFC 10073 vectors as the gate, and picks one. The service lives in `services/cloud/` in this repository with its own Cargo workspace and Wrangler configuration.

| Durable Object | One per | Holds |
| --- | --- | --- |
| `AccountDirectory` | Account | The roster chain, device records, signed prekey bundles, MLS key packages and claims, the grant generation, and presence leases kept in memory only. |
| `DeviceMailbox` | Device | Encrypted envelopes until acknowledged or expired, push token and a hibernating WebSocket. |
| `RoomLog` | Room | The ordered log of MLS handshake and application messages, the latest GroupInfo encrypted under the room's rejoin key, room access tokens and wake registrations. See [Rooms](#rooms). |

Every decision that must be atomic (roster compare-and-swap, prekey and key package claims, mailbox quota, room log append) verifies signatures first, then rechecks the head and commits inside one SQLite transaction. Cloudflare acknowledges a write once three of five replicas in different data centers have it, and each object has one writer.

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
| `PUT /v1/accounts/{account}/devices/{device}/key-packages` | That device. Signed MLS key packages, idempotent by reference. |
| `POST /v1/accounts/{account}/key-package-claims` | A room admin with a grant. Atomically claims one key package for each active device, or the last-resort package. |
| `POST /v1/rooms` | A device creating a room. Creates the room log and returns the first room access tokens. |
| `POST /v1/rooms/{room}/log` | A member with a room access token. Appends handshake or application messages and gets their sequence numbers. |
| `GET /v1/rooms/{room}/log?after={seq}` | A member with a room access token. Fetches messages after a sequence, and the latest GroupInfo for rejoining. |
| `PUT /v1/rooms/{room}/wake` | A member device. Registers or clears a mailbox handle to wake when the log grows. |

**Request authentication.** A device signs the audience, method, path, canonical query, body digest, its account and device IDs, certificate serial, a timestamp and a request ID. The account object checks that the device is active in the current roster, allows two minutes of skew and records request IDs for that window. Idempotency uses a separate, stable operation ID. A mailbox accepts reads and acknowledgements only with a short-lived authorization that the account object issues for one request, so a revoked device loses access as soon as revocation commits.

### Delivery grants

A delivery grant lets a sender use one account's mailboxes and prekeys without telling the service who the sender is.

- A recipient device asks its `AccountDirectory` to mint a grant for a contact. The grant names the account, the operations (deposit, claim, presence), an expiry, a quota class and the account's current grant generation, and carries a MAC under a key derived from a Worker secret and the account ID. Any Durable Object can check it without a lookup.
- The recipient sends the grant and its devices' mailbox handles to the contact inside an authenticated session or encrypted message. Grants are per contact and per account, so a newly linked device needs no new grants, only its handle sent to contacts. Room admins use grants to claim the key packages of accounts they invite.
- Bumping the grant generation voids every grant for the account; contacts with open sessions receive fresh ones automatically. Mailboxes enforce per-grant rate and size limits in the same transaction that admits mail.
- A compact contact card carries an introduction token: a one-use grant that allows one introduction message. Without a token, a sender can still introduce itself with a request signed by its device key, which reveals the sender's account to the service and is limited to five per sender per day and twenty per recipient per day. The recipient accepts or ignores the introduction as a contact request.

### Budget and limits

The free plan allows 100,000 Worker requests, 100,000 Durable Object requests and 100,000 SQLite row writes per day across the account. Planning modeled about 160 row writes per daily active account per day, seven per mailbox envelope, which puts the free ceiling near 625 daily active accounts. A pilot should cap at 350–400. Roster lookups must not scale with contacts per hour: they are served from the edge cache and refresh at most daily for contacts with sessions, as above. Rooms cost less per message than 1:1 mail, since a room message is stored once in the room log for every member device. The paid plan ($5 a month base) is estimated at about $6 a month for 10,000 daily active accounts and $480 for 100,000, mostly SQLite writes. Every phase that adds a route reports measured Worker requests, DO requests, rows read and written, CPU and DO duration per operation against these figures, and the schema aims for four or fewer row writes per envelope.

Mailbox limits for version 1: 32 KiB per inline envelope, 2,000 envelopes or 16 MiB pending per device, seven days retention, acknowledgement only after the recipient has committed, and a short tombstone so a retried deposit is not delivered twice. Phase 0 checks that the largest first message, with a certificate, prekey encapsulations and an attachment reference, fits in 32 KiB.

### Outages

If the service is unreachable, established contacts keep working: rosters are cached, iroh discovery and relays are separate infrastructure, and the outbox holds mail until the mailbox returns. New contacts and accounts whose cached roster has expired cannot be reached until it does. Presence leases disappear when an object is evicted, so presence is often *unknown* and the dial order falls back to history. Operators can restore a Durable Object to a point in time; a restore can roll back rosters and resurrect mail, so clients' stored roster heads and message deduplication are what keep a restore safe.

## Persistent messaging

Chat today is a frame on the call's control stream, kept in memory by Flutter and lost when the call ends. Persistent messaging moves conversations into Rust with their own storage, delivery and API.

**Storage.** Each account on an install has one encrypted database owned by Rust. Native builds use SQLite with SQLCipher, keyed by a random key that Flutter keeps in platform secure storage and passes to Rust at startup. The CLI reads its key from a file or environment variable. The web client stores encrypted records in IndexedDB under a non-extractable WebCrypto key, keeps 30 days of history by default, can turn history off, and serializes writes across tabs with a Web Lock. The store holds accounts, contacts, rosters, rooms and their MLS state, conversations, messages, the outbox, receipts and ratchet state, replacing profile, contact and room storage in [profiles_controller.dart](../../lib/controllers/profiles_controller.dart) and app startup in [main.dart](../../lib/main.dart).

**Messages.** A message has a random 128-bit ID chosen once by the sending device, a conversation ID, the author account and device, a per-device sequence number, a Lamport time, a wall-clock timestamp, and a body: text, attachment references, edits, reactions or receipts. Messages deduplicate on (conversation, authenticated author device, message ID); the same key with different content is rejected and reported. Conversations order messages by (Lamport time, author device, message ID) and accept late arrivals.

**Delivery.** Sending commits the message and one outbox entry per target device in one transaction. A message goes directly over an authenticated session when one is open or opens within the dial budget, and through the mailbox otherwise. Direct delivery needs no extra encryption: an iroh connection already encrypts end to end between the two devices, and relays only forward packets. The recipient commits the message, its deduplication record and its receipt in one transaction before acknowledging. States shown to the user are *queued*, *sent* (accepted by the mailbox), *delivered* (committed by at least one device of the recipient) and, if enabled, *read*. Mailbox deletion and delivery receipts are separate: the mailbox forgets an envelope when the device acknowledges it, and the sender learns of delivery from an end-to-end receipt.

**Mailbox encryption** (*default, pending confirmation*). Each envelope is encrypted end to end for one recipient device. Its outer form is the mailbox handle, a delivery ID and an opaque body. Inside the body:

1. *Routing header.* Either an initial-message header, naming the recipient's signed prekey and one-time or last-resort prekey IDs and carrying the X-Wing ciphertexts, or a session tag. Session tags are HMACs of a per-session key over a counter window, so the recipient finds the session in one lookup and an observer cannot link messages.
2. *First message.* The sender encapsulates with X-Wing to the recipient device's signed medium-term prekey and to its one-time prekey (or last-resort prekey), and derives the session root with HKDF over both secrets and a transcript of both certified identities, the suite, both roles, the prekey IDs and types, and the ciphertexts. The encrypted payload carries the sender's certificate and a signature over that transcript and a commitment to the first payload. The recipient checks that the sender device is active in a current roster and that its account may message this account before it commits the session or consumes a one-time key.
3. *Ratchet.* A Double Ratchet with X25519 steps, plus X-Wing steps: a device includes a fresh X-Wing public key in a message when it has none outstanding and at most every 50 messages, the peer encapsulates to it in its next message, and both mix the secret into the root key, confirmed by the next authenticated message. Healing against a quantum attacker needs traffic in both directions; one-way traffic or a compromised static prekey cannot heal on its own. Skipped message keys are capped at 1,000 per session.
4. *Edges.* Last-resort prekeys keep a replay cache of (prekey ID, ciphertext hash) for their lifetime plus seven days, and have weaker forward secrecy than one-time prekeys. If both devices start a session at once, both sessions stay usable and the one started by the lower device ID becomes primary, as in Sesame. Sending persists the ratchet advance and the exact ciphertext before upload, so a retry resends the same bytes. A message that arrives both directly and from the mailbox still advances the ratchet once.

This protocol is Telepathy's own construction. It needs an independent cryptographic review of the written specification before implementation starts, and tests under loss, reordering and simulated key compromise before release.

**Own devices.** A message is also sent to the sender's other devices, so every device shows both sides of a conversation. Contacts, nicknames, the room list and read positions travel as account sync events, signed by the sending device and encrypted under the account sync key. Each contact entry is a last-writer-wins register ordered by hybrid logical clock and device ID; clocks more than five minutes in the future are clamped, and deletions keep tombstones for 90 days. Trust pins (root keys, roster heads) and room membership are never last-writer-wins: they come only from signed rosters and MLS state.

**Attachments.** Attachments up to the inline limit travel in the envelope; the current admission check in [chat.rs](../../rust/telepathy-core/src/internal/call/chat.rs) becomes an encrypted-size limit. Larger ones are encrypted once, uploaded to R2 through a short-lived presigned URL, and referenced with their key and hash in each device's envelope. R2 support comes after inline delivery works.

## Rooms

Rooms keep their name and become persistent groups. Today a room's identity is an XOR of hashes of its members' endpoint keys ([registry.rs](../../rust/telepathy-core/src/internal/room/registry.rs)). A room now has its own key, so two rooms with the same members are different rooms, and a room stays the same room when its members change. Every room is an MLS group (RFC 9420) in which each member device is one leaf.

**Identity and authority.** The creator's main device generates the room root key and signs the genesis record: root public key, a random 32-byte nonce, creator account, creation time and the MLS suite. `RoomId = SHA-256("telepathy/room-id/v1" ‖ genesis)`, and the MLS `group_id` is the room ID. The group context carries two Telepathy extensions: the genesis, and the room roster of member accounts with their roles and the room name. The root key signs only admin set changes and root rotation, attached to the commit that makes them, and stays on the creator's main device. Admins add and remove accounts. Any device of a member account can manage its own account's leaves.

**Suite and credentials.** Rooms use `MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44` from draft-ietf-mls-pq-ciphersuites, which pairs the X25519 + ML-KEM-768 hybrid KEM with ML-DSA-44 leaf signatures. Each leaf carries a Telepathy credential: the device certificate, its account's roster digest, and a composite signature by the device signing key over the leaf's ML-DSA-44 key and the room ID. Members accept a leaf only if this chain verifies against the account's current roster. The binding of a leaf to an account is therefore hybrid, while MLS's own per-message signatures are ML-DSA-44 alone, because no MLS suite has hybrid signatures yet. Phase 0 checks whether OpenMLS can take a private-use composite signature scheme, and a hybrid suite replaces this one if the MLS working group defines one.

**Membership rules.** Members validate every commit against the room roster and the rosters of member accounts:

- An admin's commit can add or remove member accounts and their devices. Inviting an account requires a delivery grant from it, so the invitee must be a contact of the admin or accept an introduction first. The admin claims one key package for each of the invitee's active devices from the directory and sends a Welcome, with the ratchet tree, to each device's mailbox.
- A device of a member account can join by external commit if it is active in that account's roster. This is how a newly linked or recovered device enters its account's rooms. It needs the room's latest GroupInfo and ratchet tree, which every committer stores in the room log encrypted under the room's rejoin key. Members hold the rejoin key and copy it to their own devices through account sync and the link bundle, so the service never sees the room roster. An admin's commit that removes a member rotates the rejoin key. A device with no current rejoin key, because none of its account's devices still has it, needs a fresh invite.
- Any member can remove a leaf whose device has been revoked in its account's roster.
- A commit that changes the admin set or rotates the root needs the root key's signature.

**Ordering.** `RoomLog` is an append-only log of MLS messages with sequence numbers, and it does not interpret them. Handshake messages are encrypted MLS messages, so the service learns neither membership nor who committed. Every client applies, for each epoch, the first commit in log order that is valid for that epoch, and skips the rest. All honest members read the same log, so they reach the same epoch without the service validating anything. A member whose commit lost resubmits its proposals in the next epoch. Application messages name their epoch, and members buffer messages from epochs they have not reached. MLS epoch authenticators confirm that members share a state; a mismatch means a misbehaving or restored service, and clients stop sending in that room and report it.

**Delivery and retention.** A room message is encrypted once for the whole room and stored once in the log. Members fetch from their last sequence. Handshake messages are kept 30 days and application messages 7 days. A device that falls further behind rejoins by external commit and loses the application messages it missed, unless its own account's other devices still have them. When the log grows, `RoomLog` sends a wake hint to the mailboxes registered with it, which keeps the WebSocket and push path in the mailbox. Members can also send room messages directly over iroh to other members' online devices as a fast path; the log copy is authoritative and duplicates collapse on message ID.

**Access.** The room log accepts requests only with a room access token. `RoomLog` mints tokens for the creator, and admins hand them to new members inside MLS. When a member is removed, the admin's next commit carries fresh tokens for the remaining members and the log voids the old ones.

**History and removal.** A new member reads from the epoch they joined; MLS gives them no keys for earlier messages. A removed member's outbox entries and room media are cancelled as soon as their removal is applied, and the next epoch's keys exclude them.

**Calls.** A room call is scoped to the room ID and current epoch, with its own call ID. Call admission checks current MLS membership instead of the member hash, and the call derives its identifiers from the MLS exporter so they match on every member. Room generation stays as the local counter that orders one's own joins.

**Limits.** Version 1 caps rooms at 100 member devices, to keep commit sizes and Worker CPU within budget. Phase 0 measures commit and Welcome sizes with ML-DSA-44 at that size.

## Delivery phases

Each phase ends with the app working end to end, even where a later phase replaces part of it. Phases 1 and 2 run without Cloudflare, so the identity and handshake work can be tested with the current system test topology. From phase 3 the system test topology runs `workerd` with the real Worker build. The web client cannot create an account, so it is unusable between phases 1 and 4; no compatibility is needed, so this is acceptable.

### 0. Protocol specification and crypto foundation

- Write `docs/protocol/` with exact encodings, contexts, transcripts, state machines and test vectors for certificates, rosters, the session handshake, linking, grants, envelopes, Telepathy MLS credentials and room extensions.
- Create `rust/telepathy-protocol` with the suite, canonical encoding, the RFC 10073 adapter, X-Wing, HKDF derivations and BIP-39 phrases. No networking or storage; it builds for native, browser WASM and the Worker target.
- Check RFC 10073, FIPS 204 and X-Wing vectors, and cross-check the composite adapter against a second ML-DSA implementation. Fuzz every decoder.
- Measure keygen, sign and verify in release builds on desktop, Android, iOS, a browser and a deployed Worker, with malformed and maximum-size inputs. Choose native ML-DSA or WASM in the Worker based on p99 CPU against the 10 ms free plan limit.
- Build an OpenMLS spike with the chosen suite, a Telepathy credential and a storage provider over the account store, on native and in a browser. Measure commit, Welcome and key package sizes and timings for 100 devices, and check whether a private-use composite signature scheme is feasible.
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

**Exit.** Integration tests admit a valid pair in both directions and reject a wrong account, a certificate for another endpoint, a revoked device, an expired roster, a rolled-back roster, a forked roster, one bad signature component, a stripped suite, a reflected role, a proof replayed on another connection, an unknown account (with no directory request made), an oversized frame, a stalled handshake and a flood of handshakes. A room-only peer cannot place a direct call. Existing glare, room and call race tests pass with account contacts. A system test calls between two accounts.

### 3. Directory service and account resolution

- Build the Worker, `AccountDirectory`, request authentication, grants, and the roster, presence and creation routes, with edge caching for roster reads. Add `workerd` to the system test topology and a Wrangler deployment job.
- Add the directory client, the roster cache and refresh policy, presence leases and the dial planner.
- Report account-level states to Flutter: resolving, dialing a device, connected to a device, unavailable, roster expired, roster conflict.

**Exit.** System tests cover a contact added by account ID alone, a directory that is unreachable while a cached roster is valid, a conflicting roster and directory rejection of a stale or forged roster. Measured requests, rows and CPU per route are recorded. Failover to a second device is tested in phase 4, once accounts can have two devices.

### 4. Device linking and recovery

- Build `telepathy/link/1`, QR linking, enrollment with the possession signature, the link bundle and resumption.
- Add unlinking, self-unlink, revocation with retried mailbox shutdown, account sync key rotation, roster renewal and expiry warnings, and full recovery with the authority epoch and the alert for unannounced rosters.
- Add linked device management to settings and the web client's linked-only setup.

**Exit.** System tests link a desktop and a web client to a main device, dial the account and reach the linked device when the main device is offline, revoke the linked device and observe its sessions closing, recover the account on a new device and see the old main rejected, and reject a reused or expired link secret, a reflected MAC and a QR code from another linking session. A web client cannot create an account or become main.

### 5. Persistent 1:1 messages over direct sessions

- Add conversations, messages, per-device outbox entries, receipts and the message API in Rust, independent of calls. Remove the chat path through the call port and `ProtocolMessage::Chat`, and define stream dispatch so the message stream, control stream and video streams coexist on one session.
- Add own-device sync between online devices, and history transfer during linking.
- Rewrite `ChatController` and the chat widgets to read conversations from Rust. Add CLI commands and events for messages.

**Exit.** Messages persist across restarts and calls. Tests cover a crash before and after acknowledgement, a lost acknowledgement, duplicate and reordered delivery, conflicting content under one ID, a recipient offline (queued until a session opens), a message from one device appearing on the sender's other device, two browser tabs, and history transfer merging with live messages without duplicates.

### 6. Mailbox and offline delivery

- Build `DeviceMailbox`, deposits, introductions, sync, acknowledgement, expiry and the hibernating WebSocket. Build prekeys, MLS key packages and claims in `AccountDirectory`, so rooms in phase 8 can add offline devices.
- Implement the reviewed mailbox encryption protocol.
- Fan out to every device of the recipient and the sender's other devices. Move account sync to the mailbox. Add R2 attachments after inline delivery is stable.

**Exit.** A recipient device that has uploaded prekeys goes offline; a sender who has never had a session with it deposits a first message and goes offline; the recipient comes back, and later the sender sees *delivered*. Tests cover prekey exhaustion and last resort, two senders claiming at once, simultaneous session starts, partial fan-out and retry, a revoked recipient device, a full mailbox, expiry, a replayed envelope, a message arriving both directly and from the mailbox, crashes around ratchet persistence, loss and reordering, and compromise recovery. The pilot runs on the free plan with a cap of 400 daily active accounts.

### 7. Mobile push

- Register FCM on Android and FCM with APNs forwarding on iOS, with tokens stored in the mailbox.
- The mailbox sends a coalesced silent wakeup when mail stays unacknowledged past a short delay, and an incoming-call wakeup when a call targets a device without a session. Notifications carry no content.

**Exit.** Backgrounded iOS and Android devices receive messages and calls in staged tests, including Doze. An iOS app that the user force-quit receives nothing until opened, then catches up on all queued mail.

### 8. Rooms on MLS

- Build room genesis, the Telepathy credential and room extensions, `RoomLog`, room access tokens, invites with Welcomes through mailboxes, external commits for one's own devices, revoked leaf removal and the first-valid-commit rule.
- Room messages through the room log, with the direct fast path. Room calls scoped to the room ID and epoch. Remove member-hash room identity and room details sharing, replace them with room invites, and update the room handshake and the Flutter room model to check MLS membership.

**Exit.** Tests cover creating a room, inviting an account with two devices while one is offline, removing a member, renaming, two admins committing in the same epoch (every client converges on the first valid commit), an invalid commit skipped by every member, a newly linked device joining by external commit, a revoked device's leaf removed, a device returning after retention and rejoining, a removed member's late message rejected, a new member without old history, a service that serves different logs to two members (detected by epoch authenticators), and a three-member room call. The room system tests run against MLS rooms.

### 9. Several online devices and scale (follow-up)

- Stagger dials and ring every reachable device under one call ID, with one winner and cancels to the rest. Test two devices accepting at once, a late cancel and a sibling disconnecting without losing the winner. Move an active call between one's own devices.
- Move rooms to a hybrid-signature MLS suite once one is defined, keeping room IDs and history across the change with an MLS ReInit.
- Add typed pairing codes once a post-quantum PAKE is standardized. Revisit key transparency for rosters and deniable authentication.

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
| [room](../../rust/telepathy-core/src/internal/room/mod.rs) | Account-ID hash in phase 2, MLS rooms in phase 8. |
| [types.rs](../../rust/telepathy-core/src/types.rs), [flutter.rs](../../rust/telepathy-core/src/flutter.rs), [native.rs](../../rust/telepathy-core/src/native.rs) | Accounts, contacts, devices, conversations and rooms across FRB and the native API. Regenerate bindings with the frb-bindings skill. |
| `rust/telepathy-cli` and [CLI.md](../CLI.md) | Account, linking, message and room commands and events. |
| [main.dart](../../lib/main.dart), `lib/models`, `lib/controllers`, settings, contacts, chat and room widgets | Startup, accounts, linked devices, contact cards, persistent chat and rooms. |
| `system-tests` | `workerd` service, account variables, linking, offline mail and MLS room scenarios. |

## New concepts

Added to [CONCEPTS.md](../CONCEPTS.md) as each phase lands: Account, Account ID, Recovery Phrase, Main Device, Linked Device, Device Certificate, Roster, Authority Epoch, Contact Card, Safety Number, Session Authentication, Session Privileges, Dial Plan, Presence Hint, Delivery Grant, Introduction, Mailbox, Outbox, Conversation, Account Sync, Room ID, Room Log, Room Access Token, Telepathy Credential. Room is redefined as a persistent group with its own identity when phase 8 lands. Peer ID and Room Details are removed when their phases land.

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
| MLS suite and OpenMLS maturity | The PQ suites are an Internet-Draft and OpenMLS 0.10 is a release candidate. Pin versions, run the phase 0 spike in a browser, and keep room IDs stable so a suite change is an MLS ReInit. |
| Room ordering through one service | The first-valid-commit rule needs no trust in the service for validity, and epoch authenticators detect a service that serves different logs. |

## Research

Planning research is summarized here.

- Signal: [device linking and history transfer](https://signal.org/blog/a-synchronized-start-for-linked-devices/), [Sesame](https://signal.org/docs/specifications/sesame/), [PQXDH](https://signal.org/docs/specifications/pqxdh/), [SPQR](https://signal.org/blog/spqr/).
- [WhatsApp security whitepaper](https://www.whatsapp.com/security/WhatsApp-Security-Whitepaper.pdf): companion device certificates and signed device lists. [Matrix cross-signing](https://spec.matrix.org/latest/client-server-api/#cross-signing). [Keybase per-user keys](https://book.keybase.io/docs/teams/puk).
- [RFC 10073](https://www.rfc-editor.org/rfc/rfc10073.html) composite ML-DSA, [FIPS 204](https://doi.org/10.6028/NIST.FIPS.204), [X-Wing](https://datatracker.ietf.org/doc/html/draft-connolly-cfrg-xwing-kem-11).
- iroh: [connection exporter](https://docs.rs/iroh/1.6.0/iroh/endpoint/struct.Connection.html#method.export_keying_material), [address lookup](https://docs.iroh.computer/connecting/dns-address-lookup), [pkarr packet limits](https://docs.rs/iroh-dns/1.7.0/iroh_dns/pkarr/struct.SignedPacket.html). A pkarr packet cannot hold a composite signature, so the directory is authoritative and pkarr stays an address lookup.
- Cloudflare: [Durable Objects limits](https://developers.cloudflare.com/durable-objects/platform/limits/) and [pricing](https://developers.cloudflare.com/durable-objects/platform/pricing/), [WebSocket hibernation](https://developers.cloudflare.com/durable-objects/best-practices/websockets/), [ML-DSA in Workers](https://blog.cloudflare.com/workers-ml-kem-ml-dsa-support/).
- Rooms: [RFC 9420](https://www.rfc-editor.org/rfc/rfc9420.html), [RFC 9750](https://www.rfc-editor.org/rfc/rfc9750.html) on delivery services, [MLS PQ suites](https://datatracker.ietf.org/doc/html/draft-ietf-mls-pq-ciphersuites-08), [OpenMLS ML-DSA in the libcrux provider](https://github.com/openmls/openmls/issues/2169).

