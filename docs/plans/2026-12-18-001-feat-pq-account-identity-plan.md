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
| Account recovery | A 24-word recovery phrase encodes the 256-bit account seed. It restores signing power over the account and an encrypted backup of account state (contacts, rooms, grants and settings), but not message history. |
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

- **The seed is the account.** Whoever holds the account seed, through the main device or the phrase, has the same power as the owner and can read the account-state backup with its contact list. Recovery after loss works. After suspected theft or exposure of the seed, the user creates a new account and contacts re-verify. Devices alert when a roster appears that the main device did not announce (see [Recovery](#recovery)), which makes misuse visible without preventing it.
- **The directory can withhold updates.** It cannot forge a roster, but it can serve an older one until its freshness statement expires. The freshness lifetime bounds how long a revocation can be hidden from a contact who learns nothing newer from any other source.
- **The main device is a single point of authority.** A main device offline for 60 days makes the whole account unreachable for new sessions, and a stolen linked device cannot be revoked until the main device is available. Linked devices and contacts warn before this happens.
- **Hybrid signatures are transferable.** A signed handshake or initial message proves who sent it. Signal-style deniability would need a different protocol and is not a goal.
- **Cloudflare sees traffic metadata.** It sees IP addresses, timing and sizes. It can link mailboxes to the accounts that own them, rooms to the mailboxes they wake, and repeated deposits made under one grant, and from these an operator could reconstruct much of the contact and room graph. Rosters are public by account ID and reveal device counts and endpoint IDs, which pkarr resolves to addresses; a setting publishes relay addresses only. It does not see message contents, sender identities on delivered mail, or room rosters.
- **The web client trusts its host.** Whoever serves the web app can ship code that reads a linked web device's keys. Web stays a linked device so that this never exposes the account root.
- **MLS messages carry ML-DSA-44 signatures only.** No MLS suite has hybrid signatures yet. Room membership is still bound to hybrid device certificates, but the per-message signature inside a room has no classical component. See [Rooms](#rooms).

## Cryptographic suite

All new signatures use **RFC 10073 composite ML-DSA-65 + Ed25519** (`id-MLDSA65-Ed25519-SHA512`) with Telepathy-specific context strings. Both components must verify. Telepathy encodes composite keys and signatures in the RFC's raw form inside its own canonical objects, with no X.509.

| Purpose | Primitive | Notes |
| --- | --- | --- |
| Account root, device signing and room genesis keys | Composite ML-DSA-65 + Ed25519 | Public key 1,984 B, signature 3,373 B. |
| Asynchronous key agreement (prekeys, ratchet steps) | X-Wing (X25519 + ML-KEM-768) as a bare KEM, combined with HKDF | The `x-wing` crate implements draft 06. Phase 0 pins draft 06 or vendors the current draft, records it in the suite ID and tests against its vectors. |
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
| Device ID | 16 random bytes per account on each install | Public in the roster | Stable while that account stays on that install. Reinstalling or re-enrolling creates a new device ID and new keys. |
| Device prekeys | Randomly on each device | That device | X-Wing keys and an X25519 ratchet key, signed by the device signing key, for mailbox sessions. |
| Mailbox handle | 32 random bytes per device | That device and the contacts it gives a grant to | Addresses the device's mailbox. Not in the public roster. |
| Account sync key | Randomly by the main device, rotated on every revocation | All current devices of the account | Encrypts account sync events between one account's own devices. |
| MLS key packages | Randomly on each device | That device | One-use MLS key packages and a last-resort package, published to the directory so the device can be added to rooms while offline. |
| Room genesis key | Randomly at room creation, erased after use | Nobody | Signs the room genesis once. Later authority comes from the room's admin list. |
| Room log authority key | Randomly at room creation | Room admins, shared inside MLS | Signs token issue and revocation requests to the room log. |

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

The roster has two signed parts, both signed by the account root.

The **membership roster** (context `telepathy/roster/v1`) lists the account's active devices and changes only when a device is linked or revoked or the account is recovered.

| Field | Meaning |
| --- | --- |
| `account_id`, `account_root_key` | The key must hash to the account ID. |
| `authority_epoch` | Increases when a recovery phrase makes a new main device. |
| `version`, `previous_digest` | Version increases by one with each change, across epochs, and chains to the previous membership roster. |
| `devices` | For each active device: certificate digest, device ID, endpoint ID, role and platform. Exactly one native `Main`. Device IDs and endpoint IDs are unique. |
| `revoked` | Device IDs and certificate serials removed so far. |

The **freshness statement** (context `telepathy/roster-fresh/v1`) names the account, authority epoch, version and digest of the current membership roster, an issue time and an expiry no more than 60 days later. The main device issues a new one every week. Freshness statements are not chained, so renewal adds nothing to the chain.

**Ordering.** Rosters order by `(authority_epoch, version)`. A client stores the newest verified membership roster and freshness statement for every account it knows.

- A roster with a lower authority epoch than the stored one is superseded and discarded silently. This is what an old main device produces after the account has been recovered elsewhere.
- A newer roster in the same epoch is accepted only if it links to the stored one through `previous_digest`. The directory keeps the whole chain, which changes only on device changes, and serves the links after a given version.
- A newer roster that does not link, or two rosters with the same epoch and version, is a fork. The client keeps the old one, refuses new sessions with that account and shows a warning. The warning clears when a roster arrives that links from the stored one with a higher `(authority_epoch, version)`.
- A higher epoch is accepted when its root signature verifies, since only the seed can sign it. Its first roster names the last version of the previous epoch it replaces.

The source of a roster (directory, contact card, handshake, account sync) does not matter, since the signatures and the chain decide. The main device sends a roster to anyone only after the directory has accepted it, and the directory accepts a chain suffix so that the main device can repair it after a service restore.

**Time.** Validity checks allow five minutes of clock skew. A client never lets its notion of time move backward past the newest `issued_at` it has verified, so a clock rollback cannot revive an expired statement. A statement issued more than five minutes in the future shows a clock error.

**What a new roster does.** Learning a newer roster or reaching the expiry of a freshness statement revalidates everything that depends on it: open sessions with that account's devices, live calls, queued outbox entries, mailbox sessions and room leaves. A session whose peer device is no longer active closes, a call with it ends, and queued mail for it is cancelled. An expired freshness statement blocks new sessions and mailbox sends to that account until a fresh one arrives, and existing sessions close as well. This makes the 60-day lifetime a real bound on hidden revocations.

**Renewal.** The main device renews whenever it is online, including from a background push in phase 7. From two weeks before expiry, the account's linked devices tell the user to open the main device, and contacts see that the account will soon be unreachable.

### Contact card

A contact card is what users exchange as a QR code or a `telepathy://contact/...` link. The compact form holds the account ID, a display name, the current `(authority_epoch, version)` as a floor, and an introduction token (see [Delivery grants](#delivery-grants)), which fits a small QR code. The client fetches the root key and roster from the directory, checks that the key hashes to the ID, and rejects a roster older than the floor, so a directory cannot hand a new contact a stale roster. A full card with the root key and roster exists for exchange without the directory. Verification compares a safety number derived from both account IDs, as in Signal.

## Session authentication

PR #123 makes every peer QUIC connection use X25519MLKEM768, so live traffic is protected against recording today and decrypting later. It does not authenticate anything beyond iroh's Ed25519 endpoint keys. The new handshake adds post-quantum authentication of the account and device before the session directory admits the connection.

**ALPNs.** The endpoint advertises `telepathy/session/3` for peer sessions and `telepathy/link/1` for linking. Link connections are rejected unless a linking screen is open. The `peer_crypto` policy, hybrid-only on native through the endpoint hook and in the browser provider, covers both. Neither ALPN accepts 0-RTT data.

**Messages.** The dialer opens the first bidirectional stream; no other stream is accepted before admission.

1. **ClientHello**: offered suites, client nonce, the dialer's account ID and certificate, the account ID it expects to reach, the dialer's own roster version and digest, and the version and digest it has cached for the expected account.
2. **ServerHello**: selected suite, server nonce, the listener's account ID and certificate, its own roster head, the head it has cached for the dialer's account, any newer roster links or freshness statement the dialer lacks, and the listener's signature.
3. **ClientFinish**: any newer roster links or freshness statement the listener lacks, and the dialer's signature. Roster material in a handshake is limited to 48 KiB; anything larger is fetched from the directory after a retryable rejection.
4. **Admit** with the session's privileges, or **Reject** with a generic reason.

**Transcript.** `E = export_keying_material(32, "EXPORTER-telepathy-session-auth-v1", context = ALPN)` after the QUIC handshake completes. The listener signs, under `telepathy/session-server/v1`, the hash of `E ‖ ALPN ‖ ClientHello ‖ ServerHello without its signature`. The dialer signs, under `telepathy/session-client/v1`, the hash of the same input followed by the listener's signature and `ClientFinish` without its own signature. Every field above is inside one of these hashes, including the offered and selected suites, so stripping a suite or reflecting a role breaks a signature. A missing exporter is a failure.

**Order of checks on the listener.**

1. Bound the work before spawning a worker, in the accept loop of [iteration.rs](../../rust/telepathy-core/src/internal/runtime/manager/iteration.rs): at most 16 handshakes in progress per endpoint, 2 per remote endpoint ID, 4 per remote IP on direct paths, and 32 in total over relay paths, where many peers share a relay's address. Each frame before admission is limited to 64 KiB and the whole handshake to 10 seconds.
2. Check that the ClientHello names this account as the one it expects. Look up the dialer's claimed account ID in local policy: a contact, a member of a room the user belongs to, or one of the local account's own devices. If it is none of these, reject generically, before any signature verification, directory request or signing. The only exception is the rate-limited contact-request window after a recovery (see [Recovery](#recovery)).
3. Check that the certificate's `endpoint_id` equals `connection.remote_id()` and that the certificate's root signature verifies against the pinned root. Then sign the ServerHello. The handshake itself never contacts the directory.
4. After ClientFinish, apply any roster material it carries, then check that the dialer's device is active under a current freshness statement, and verify both components of the dialer's signature.
5. Recompute privileges from the now-current rosters, then send Admit. If the dialer's device is not active in the newest roster the listener has, reject with a retryable reason; the listener may then refresh that account's roster from the directory, rate-limited per account and outside the handshake.

The dialer runs the same checks against the account it meant to reach.

**Privileges.** Admission returns a set: *contact* (direct calls and 1:1 messages), *room member* for specific room IDs (room calls for those rooms only), and *own device* (account sync and, for the main device, device management). A peer that is only a room member cannot place a direct call by leaving out the room context; today's room-hash check in [incoming.rs](../../rust/telepathy-core/src/internal/session/negotiation/incoming.rs) falls through to a direct call, so negotiation must check the privilege first.

**Size.** A cold handshake sends one certificate (device key and root signature), one freshness statement and one handshake signature, about 12 KB each way. Cached certificates and statements cut that to the 3.4 KB signature.

**Glare and sessions.** Collision resolution in [collision.rs](../../rust/telepathy-core/src/internal/directory/collision.rs) keeps comparing the two devices' endpoint keys, since a collision is between two devices. All three connection paths in [connect.rs](../../rust/telepathy-core/src/internal/session/connect.rs) (inbound, direct dial and room dial) authenticate before candidate handoff. Sessions stay keyed by remote endpoint in the directory, with an index from account to its device sessions, and account availability aggregates over its devices.

## Resolving and dialing an account

A contact is an account ID with a pinned root key, a cached roster and per-device history. Starting a session or a call names the account. The runtime resolves it to a device in three steps, all under one deadline of 20 seconds.

1. **Roster.** Use the cached roster unless it has expired, the last dial pass failed, or a peer showed a newer version during a handshake. Otherwise fetch it from the directory with `If-None-Match` on the cached digest. Contacts with open sessions refresh at most once a day. If the directory is unreachable, an unexpired cached roster is enough.
2. **Candidate order.** Active devices in this order: one with an authenticated session already open; ones whose mailbox reports a connected app in the foreground; the one that most recently completed a session with us; the main device; the rest. Presence is a hint, never authorization.
3. **Dial.** Try candidates one at a time with a per-device connect budget (3 seconds, 6 for a device reported online). The first device that completes the session handshake wins and the rest are cancelled. If every candidate fails, refetch the roster once and make a second pass within the same deadline before reporting the account unavailable.

iroh still turns an `EndpointId` into relay and direct addresses through the configured pkarr and DNS lookup. A presence answer also carries the device's home relay URL, which the dialer adds to the `EndpointAddr` so a cold lookup can skip DNS.

**Prepared for several online devices.** The dial planner returns an ordered candidate list and a stagger interval. Version 1 uses an unlimited stagger, which dials one device at a time. Call ownership moves to the account: a call attempt has an account-level call ID and a set of per-device attempts, across the call slot in [slot.rs](../../rust/telepathy-core/src/internal/call/slot.rs), prompts in [prompts.rs](../../rust/telepathy-core/src/internal/directory/prompts.rs) and offer continuity in [continuity.rs](../../rust/telepathy-core/src/internal/directory/continuity.rs). In version 1 the set has one member. Phase 9 shortens the stagger and forks an offer to every device that answers, with the first acceptance winning.

**Account-level glare.** Endpoint glare in [collision.rs](../../rust/telepathy-core/src/internal/directory/collision.rs) resolves two connections between the same two devices. Two accounts can also call each other from different device pairs at the same moment. Each call carries its account-level call ID, and when a device sees an incoming offer from an account it is already calling, the call placed by the account with the lower account ID survives on both sides and the other is cancelled.

**Messages use a different policy.** The first-device-wins rule applies only to calls. Message delivery dials every active device of the recipient independently, because each device has its own outbox entry.

## Device linking

Linking follows Signal: one device shows a QR code, the other scans it, the user confirms on both devices, and the new device receives a certificate and the account's state. The main device must be online for linking, unlinking and roster renewal, but not for ordinary use of linked devices.

### QR linking

Usually the new device shows the code and the main device scans it. A main device without a camera, such as a desktop, can show the code instead, and the new device scans it; the steps are the same with the dialing direction reversed. Link payloads are accepted only inside the linking screen, never from a deep link or the contact scanner, because tricking users into scanning a link code is a known attack on Signal.

1. The new device generates its endpoint key, signing key and device ID. The displaying device runs an endpoint that accepts `telepathy/link/1` and shows a QR code with its endpoint ID, home relay URL, its role, a 16-byte invitation ID and a fresh 256-bit link secret.
2. The scanning device dials that endpoint over iroh. QUIC already runs X25519MLKEM768, and the dialer checks that `remote_id()` equals the endpoint ID in the code.
3. Both sides derive two confirmation keys with HKDF from the link secret over the TLS exporter, the invitation ID, both endpoint IDs, both roles and both nonces, one key per direction. Each side sends an HMAC of the transcript under its own direction's key and checks the other's. A reflected MAC fails because the keys differ by direction. A 256-bit secret resists quantum search, so the link is authenticated against a quantum attacker as well as encrypted.
4. The main device sends its account ID, display name and certificate. The new device shows that account and asks the user to confirm that this is the account they meant to join.
5. The new device sends an enrollment request: device name, platform, public keys and a signature over the transcript with its new signing key. The main device shows the request and asks the user to confirm.
6. The main device builds the exact certificate body and a resumption key derived from the transcript, sends both, and receives the new device's possession signature over the body.
7. The main device signs the next membership roster and a freshness statement and publishes them to the directory with compare-and-swap.
8. Only then does the main device send the link bundle: the account root public key, the certificate, the roster chain, the account sync key, contacts, rooms with their rejoin keys, and settings. From phase 5, history can follow, as an encrypted archive with a snapshot cursor that live messages merge into without duplicates.
9. Both devices record the invitation as used. If the connection breaks after step 7, the new device reconnects and authenticates with the resumption key, and the main device resumes the bundle only to that device and endpoint.

The link secret works once and expires after five minutes. No server is involved, since one device dials the other through iroh.

### Typed codes

Version 1 links by QR code only. A typed code would need a PAKE, and the standardized ones (CPace, SPAKE2) are classical, so a quantum attacker active during pairing could impersonate either side. Typed codes return once a post-quantum PAKE is standardized; phase 9 tracks this.

### Unlinking and revocation

The main device removes a device by signing a roster that lists it under `revoked`, publishing it, and sending a new account sync key to the remaining devices over their pairwise sessions or mailboxes. Devices and contacts that learn of the roster apply [what a new roster does](#roster). The account's other devices remove the revoked device's leaves from every room. The directory disables the device's mailbox, closes its WebSocket, removes its push token and tells the mailbox to refuse it, retrying through a durable queue in the account object until each step is acknowledged. A linked device that unlinks itself sends a request to the main device and erases its keys. A revoked device keeps whatever it already decrypted.

**Dead devices.** Certificates do not expire, and a browser can evict a web device's storage without warning. The directory records the last day each device synced its mailbox. After 45 days without a sync, the main device suggests revoking it, and senders treat its full mailbox as skipped instead of retrying.

### Recovery

The recovery phrase restores signing power over the account and the account-state backup. It cannot restore message history or the old devices' keys.

**Account-state backup.** The main device keeps an encrypted backup of the account's contacts with their pinned root keys and roster heads, the room list with rejoin keys, the grants it has issued to contacts, and settings. Messages are never included. The backup is encrypted with ChaCha20-Poly1305 under a key derived from the seed with the label `telepathy/account-backup/v1`, so only a holder of the seed can read it, and is stored in `AccountDirectory` with a version number. Changes made on linked devices reach the main device through account sync. The main device uploads a new backup at most once an hour after a change, signed with the account root, and the directory keeps only the latest, up to 1 MiB.

1. The new device rebuilds the account root from the phrase, fetches the roster chain, and downloads and decrypts the backup with a request signed by the account root.
2. The user chooses which linked devices to keep. The old main device is always revoked.
3. The new device signs a membership roster with `authority_epoch + 1`, the next version, itself as `Main`, and every revoked device listed, together with a freshness statement. It publishes them with compare-and-swap against the exact current head. The root signature is the only authorization the directory needs, so recovery works even if the old freshness statement has expired. Contacts discard any later roster from the old main device, since its epoch is lower.
4. It restores contacts, settings and the room list from the backup and sends a new account sync key to the kept devices, which sync anything newer. It rejoins each room through an external commit, using rejoin keys from the backup or from the kept devices. A room whose rejoin key changed after the last backup, with no kept device to supply the new one, needs a fresh invite.
5. It sends each contact a fresh grant and its new mailbox handle, through a session when the contact is online and through the contact's mailbox otherwise, using the contact's grant stored in the backup. A former device that wants back in enrolls again with a new device ID and keys.

**Missing or stale backup.** If the backup is missing, for example because the main device was lost before its first upload, or is missing contacts added since, contacts may be unknown to the recovered device. For 30 days after recovery, it treats handshakes from unknown accounts as contact requests instead of rejecting them, at most ten a day and one at a time, so those contacts can reach it and be accepted again.

**Visible misuse.** The main device announces every roster it publishes to its own devices through account sync. A device that sees a roster its main device did not announce, including one with a higher epoch, warns the user that the account key was used elsewhere, unless the user confirms that they performed the recovery. The intended response to misuse is a new account.

## Hosted services on Cloudflare

One Worker serves a versioned HTTPS API and routes to three SQLite-backed Durable Object classes. The Worker is written in Rust with `workers-rs` and shares `telepathy-protocol` with the clients, so encoding and verification have one implementation. Phase 0 measures Worker CPU for composite verification in WASM against Workers' native ML-DSA-65 WebCrypto support (behind the `webcrypto_modern_algorithms` flag), with RFC 10073 vectors as the gate, and picks one. The service lives in `services/cloud/` in this repository with its own Cargo workspace and Wrangler configuration.

| Durable Object | One per | Holds |
| --- | --- | --- |
| `AccountDirectory` | Account | The roster chain and current freshness statement, device records with their last sync day, signed prekey bundles, MLS key packages and claims, the grant generation, and the encrypted account-state backup. |
| `DeviceMailbox` | Device | Encrypted envelopes until acknowledged or expired, the grant generation and denied grants, a pending-wake flag, push token, pending call invitations, and a hibernating WebSocket that also answers presence. |
| `RoomLog` | Room | The ordered log of MLS handshake and application messages, the latest GroupInfo encrypted under the room's rejoin key, room access tokens and wake registrations. See [Rooms](#rooms). |

Every decision that must be atomic (roster compare-and-swap, prekey and key package claims, mailbox quota, room log append) verifies signatures first, then rechecks the head and commits inside one SQLite transaction. Cloudflare acknowledges a write once three of five replicas in different data centers have it, and each object has one writer.

### API

| Route | Caller and behavior |
| --- | --- |
| `PUT /v1/accounts/{account}/roster` | Main device or recovery. Accepts a membership roster chain suffix and freshness statement only if they verify and extend the stored head. The first roster needs a proof-of-work creation stamp. |
| `GET /v1/accounts/{account}/roster` | Anyone who knows the account ID. Returns the head and freshness statement, cached at the edge for five minutes so repeated lookups skip the Durable Object. |
| `GET /v1/accounts/{account}/roster/chain?after={version}` | Anyone who knows the account ID. Returns the links after a version. |
| `PUT`, `GET /v1/accounts/{account}/backup` | Requests signed by the account root. The main device replaces the encrypted account-state backup if the version is higher; a recovering device downloads it. |
| `PUT /v1/accounts/{account}/devices/{device}/prekeys` | That device. Signed prekey bundle, idempotent by key ID. |
| `POST /v1/accounts/{account}/grants` | A device of the account. Mints delivery grants and introduction tokens, or bumps the grant generation to void them all. |
| `POST /v1/accounts/{account}/prekey-claims` | A sender with a grant. Atomically claims one one-time prekey for each active device, or returns the last-resort key, together with each device's mailbox handle. |
| `GET /v1/mailboxes/{handle}/presence` | A sender with a grant. Returns *online* while the device's app holds a foreground WebSocket, else *unknown*, with its relay URL hint. |
| `POST /v1/mail/deposits` | A sender with grants. Batches of envelopes for several mailboxes. The sender is not identified. |
| `POST /v1/mail/introductions` | A sender with an introduction token or a signed request. A small, rate-limited first message to an account that has not given the sender a grant. |
| `POST /v1/mailboxes/{handle}/sync` | The mailbox's device. Acknowledges delivered IDs, fetches the next page, records the day's sync and gets a one-use WebSocket ticket. |
| `GET /v1/mailboxes/{handle}/events` | The mailbox's device. Hibernating WebSocket that sends a *mail available* hint. |
| `PUT /v1/mailboxes/{handle}/push` | The mailbox's device. Sets or clears its APNs, PushKit or FCM token. |
| `PUT`, `DELETE /v1/mailboxes/{handle}/denied` | The mailbox's device. Denies or restores one grant, for blocking a contact. |
| `POST /v1/mailboxes/{handle}/call-invites` | A caller with a grant. Records a signed, expiring call invitation with its account-level call ID, and wakes the device. A later request from the same grant cancels it. |
| `PUT /v1/accounts/{account}/devices/{device}/key-packages` | That device. Signed MLS key packages, idempotent by reference. |
| `POST /v1/accounts/{account}/key-package-claims` | A room admin with a grant. Atomically claims one key package for each active device, or the last-resort package. |
| `POST /v1/rooms` | A device creating a room. Creates the room log, registers the log authority public key and returns the creator's room access token. |
| `POST /v1/rooms/{room}/log` | A member with a room access token. Appends encrypted entries and gets their sequence numbers. |
| `POST`, `DELETE /v1/rooms/{room}/tokens` | Requests signed with the room log authority key. Issues a token for a new member device or revokes the tokens of removed devices. A member can also rotate its own token with its current one. |
| `GET /v1/rooms/{room}/log?after={seq}` | A member with a room access token. Fetches entries after a sequence, and the latest encrypted GroupInfo and ratchet tree for joining. |
| `PUT /v1/rooms/{room}/wake` | A member device. Registers or clears a mailbox handle to wake when the log grows. |

**Request authentication.** A device signs the audience, method, path, canonical query, body digest, its account and device IDs, certificate serial, a timestamp and a request ID. The account object checks that the device is active in the current roster, allows two minutes of skew and keeps request IDs for that window in memory; idempotency, not replay storage, protects writes. Idempotency uses a separate, stable operation ID. A mailbox accepts reads and acknowledgements only with a short-lived authorization that the account object issues for one request, so a revoked device loses access as soon as revocation commits.

### Delivery grants

A delivery grant lets a sender use one account's mailboxes, prekeys and presence without telling the service who the sender is.

- A recipient device asks its `AccountDirectory` to mint a grant for a contact. The grant names the account, a grant ID, the operations (deposit, claim, presence, call invite), an expiry of up to 30 days, a quota class and the account's current grant generation, and carries a MAC under a key derived from a Worker secret and the account ID. Any Durable Object can check the MAC without a lookup.
- The recipient sends the grant to the contact inside an authenticated session or encrypted message, and renews it in the same way before it expires. A prekey claim returns the mailbox handles of all active devices, so a newly linked device needs no new grants and an offline contact learns its handle when it next sends.
- Each mailbox also stores its account's current grant generation and a list of denied grant IDs. Bumping the generation, which voids every grant, is pushed to every mailbox through the account object's durable queue. Blocking one contact adds that contact's grant ID to the denied list of each of the user's mailboxes. Mailboxes enforce per-grant rate and size limits in the same transaction that admits mail.
- Grants are stable pseudonyms: the service can tell that deposits come from the same grant, though not from whom.
- A contact card carries an introduction token: a grant that allows only introductions, at most three a day per token, so a published card keeps working. Without a token, a sender can still introduce itself with a request signed by its device key, which reveals the sender's account to the service and is limited to five per sender per day and twenty per recipient per day. The recipient accepts or ignores the introduction as a contact request.

### Budget and limits

The free plan allows 100,000 Worker requests, 100,000 Durable Object requests and 100,000 SQLite row writes per day across the Cloudflare account, and stops serving until midnight UTC once any of them runs out. Planning modeled about 160 row writes per daily active account per day, seven per 1:1 mailbox envelope, which puts the free ceiling near 625 daily active accounts. That model has no rooms yet. A room append fetches once per member device and can wake every member mailbox, so one busy 100-device room can use a large share of the daily request quota.

The design limits this in several ways:

- Mailbox wakes coalesce: a mailbox already flagged as pending ignores further wakes until its device syncs.
- Roster heads are served at a path without a query string from the edge cache. Cache hits still count as Worker requests but not as Durable Object requests.
- Roster lookups refresh at most daily for contacts with sessions.
- Replay IDs live in memory.
- A WAF rate rule sheds unauthenticated request floods before they reach the Worker.

The free plan suits internal testing only. Any pilot with outside users runs on the paid plan ($5 a month base), where planning estimated about $6 a month for 10,000 daily active accounts and $480 for 100,000, mostly SQLite writes, before rooms. Phase 0 extends the model with rooms, and every phase that adds a route reports measured Worker requests, Durable Object requests, rows read and written, CPU and duration per operation. The schema aims for four or fewer row writes per envelope.

Mailbox limits for version 1: 32 KiB per inline envelope, 2,000 envelopes or 16 MiB pending per device, seven days retention, acknowledgement only after the recipient has committed, and a short tombstone so a retried deposit is not delivered twice. Phase 0 checks that the largest first message, with a certificate, prekey encapsulations and an attachment reference, fits in 32 KiB.

### Outages

If the service is unreachable, established contacts keep working: rosters are cached, iroh discovery and relays are separate infrastructure, and the outbox holds mail until the mailbox returns. New contacts and accounts whose cached roster has expired cannot be reached until it does. Presence comes from a mailbox's live WebSocket, so a device in the background shows as *unknown* and the dial order falls back to history. Operators can restore a Durable Object to a point in time; a restore can roll back rosters and resurrect mail, so clients' stored roster heads and message deduplication are what keep a restore safe.

## Persistent messaging

Chat today is a frame on the call's control stream, kept in memory by Flutter and lost when the call ends. Persistent messaging moves conversations into Rust with their own storage, delivery and API.

**Storage.** Each account on an install has one encrypted database owned by Rust. Native builds use SQLite with SQLCipher, keyed by a random key that Flutter keeps in platform secure storage and passes to Rust at startup. The CLI reads its key from a file or environment variable. The web client stores encrypted records in IndexedDB under a non-extractable WebCrypto key, keeps 30 days of history by default, and can turn history off. One tab per account owns the runtime, elected with a Web Lock; other tabs proxy to it, so ratchet and MLS state have one writer. The store holds accounts, contacts, rosters, rooms and their MLS state, conversations, messages, the outbox, receipts and ratchet state, replacing profile, contact and room storage in [profiles_controller.dart](../../lib/controllers/profiles_controller.dart) and app startup in [main.dart](../../lib/main.dart).

**Messages.** A message has a random 128-bit ID chosen once by the sending device, a conversation ID, the author account and device, a per-device sequence number, a Lamport time, a wall-clock timestamp, and a body: text, attachment references, edits, reactions or receipts. Messages deduplicate on (conversation, authenticated author device, message ID); the same key with different content is rejected and reported. Conversations order messages by (Lamport time, author device, message ID) and accept late arrivals.

**Delivery.** Sending commits the message and one outbox entry per target device in one transaction. A message goes directly over an authenticated session when one is open or opens within the dial budget, and through the mailbox otherwise. Direct delivery needs no extra encryption: an iroh connection already encrypts end to end between the two devices, and relays only forward packets. The recipient commits the message, its deduplication record, its receipt, the ratchet advance, the deletion of used message keys and any consumed one-time prekey in one transaction before acknowledging. Messages delivered directly are authenticated by the session and carry no transferable signature; the first mailbox message carries one. States shown to the user are *queued*, *sent* (accepted by the mailbox), *delivered* (committed by at least one device of the recipient) and, if enabled, *read*. Mailbox deletion and delivery receipts are separate: the mailbox forgets an envelope when the device acknowledges it, and the sender learns of delivery from an end-to-end receipt.

**Mailbox encryption.** Each envelope is encrypted end to end for one recipient device. Its outer form is the mailbox handle, a delivery ID and an opaque body. Inside the body:

1. *Routing header.* Either an initial-message header, naming the recipient's signed prekey and one-time or last-resort prekey IDs and carrying the X-Wing ciphertexts, or a session tag. Session tags are HMACs of a per-session key over a counter window, so the recipient finds the session in one lookup and an observer cannot link messages.
2. *First message.* The initial header also carries the sender's first X25519 ratchet key, and the recipient's prekey bundle includes a signed X25519 ratchet key, which start the Double Ratchet. The sender encapsulates with X-Wing to the recipient device's signed medium-term prekey and to its one-time prekey (or last-resort prekey), and derives the session root with HKDF over both secrets and a transcript of both certified identities, the suite, both roles, the prekey IDs and types, and the ciphertexts. The encrypted payload carries the sender's certificate and a signature over that transcript and a commitment to the first payload. The recipient checks that the sender device is active in a current roster and that its account may message this account before it commits the session or consumes a one-time key.
3. *Ratchet.* A Double Ratchet with X25519 steps, plus X-Wing steps: a device includes a fresh X-Wing public key in a message when it has none outstanding and at most every 50 messages, the peer encapsulates to it in its next message, and both mix the secret into the root key, confirmed by the next authenticated message. Healing against a quantum attacker needs traffic in both directions; one-way traffic or a compromised static prekey cannot heal on its own. Skipped message keys are capped at 1,000 per session.
4. *Edges.* Last-resort prekeys keep a replay cache of (prekey ID, ciphertext hash) for their lifetime plus seven days, and have weaker forward secrecy than one-time prekeys. If both devices start a session at once, both sessions stay usable and the one started by the lower device ID becomes primary, as in Sesame. Sending persists the ratchet advance and the exact ciphertext before upload, so a retry resends the same bytes. A message can arrive both directly, as plaintext over an authenticated session, and from the mailbox. The recipient still decrypts the mailbox copy so the ratchet advances, then commits nothing new and acknowledges it as a duplicate.

This protocol is Telepathy's own construction. It needs an independent cryptographic review of the written specification before implementation starts, and tests under loss, reordering and simulated key compromise before release.

**Own devices.** A message is also sent to the sender's other devices, so every device shows both sides of a conversation. Contacts, nicknames, the room list and read positions travel as account sync events, signed by the sending device and encrypted under the account sync key. Each contact entry is a last-writer-wins register ordered by hybrid logical clock and device ID; clocks more than five minutes in the future are clamped, and deletions keep tombstones for 90 days. Trust pins (root keys, roster heads) and room membership are never last-writer-wins: they come only from signed rosters and MLS state.

**Attachments.** Attachments up to the inline limit travel in the envelope; the current admission check in [chat.rs](../../rust/telepathy-core/src/internal/call/chat.rs) becomes an encrypted-size limit. Larger ones are encrypted once, uploaded to R2 through a short-lived presigned URL, and referenced with their key and hash in each device's envelope. R2 support comes after inline delivery works.

## Rooms

Rooms keep their name and become persistent groups. Today a room's identity is an XOR of hashes of its members' endpoint keys ([registry.rs](../../rust/telepathy-core/src/internal/room/registry.rs)). A room now has its own identity, so two rooms with the same members are different rooms, and a room stays the same room when its members change. Every room is an MLS group (RFC 9420) in which each member device is one leaf.

**Identity and authority.** The creator generates a one-time genesis key and signs the genesis record: genesis public key, a random 32-byte nonce, creator account, creation time and the MLS suite. The genesis secret is then erased. `RoomId = SHA-256("telepathy/room-id/v1" ‖ genesis)`, and the MLS `group_id` is the room ID. The group context carries two Telepathy extensions: the genesis, and the room roster. The room roster lists member accounts with their roles, the room name, and for each member account the `(authority_epoch, version, digest)` of the account roster the room currently relies on. The creator is the first admin. Admins change the member list, roles and name through commits. Because authority belongs to admin accounts and not to a key on one device, recovering an admin's account keeps its admin role, and an admin who leaves hands the role to another member first.

**Suite and credentials.** Rooms use `MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44` from draft-ietf-mls-pq-ciphersuites, which pairs the X25519 + ML-KEM-768 hybrid KEM with ML-DSA-44 leaf signatures. A leaf's credential is compact: the account ID, the device certificate digest, and a composite signature by the device signing key over the domain-separated leaf contents (HPKE key, signature key, capabilities, and for update and commit leaves the group ID and leaf index), with the signature field itself left empty. Certificates are fetched from the directory or room log by digest and cached. The countersignature binds both MLS keys to the device's hybrid key, so a break of ML-DSA-44 alone cannot add or impersonate a device. MLS's own per-message signatures are still ML-DSA-44 alone, because no MLS suite has hybrid signatures yet. Phase 0 must show that OpenMLS lets Telepathy add and check this countersignature on key packages, updates, commit paths and external commits; otherwise a private-use composite signature scheme becomes required before phase 8.

**Membership rules.** Whether a commit is valid depends only on the room's current state and on evidence carried in the log, never on a member's own roster cache or clock, so every member reaches the same verdict.

- A commit that relies on a newer account roster than the room roster records, for example to add a newly linked device or remove a revoked one, carries that roster's chain links and freshness statement, and updates the recorded version.
- An admin's commit can add or remove member accounts and their devices. Inviting an account requires a grant from it, so the invitee must be a contact of the admin or accept an introduction first. The admin claims a key package for each of the invitee's active devices.
- A device of a member account can join by external commit if the carried roster lists it as active. This is how a newly linked or recovered device enters its account's rooms.
- Any member can remove a leaf whose device the carried roster revokes. A member that learns of a revocation does not reject anything retroactively; it commits the removal with the evidence.
- Expiry is judged against the time the log assigned to the entry, not the member's clock.

**Ordering.** `RoomLog` is an append-only log with sequence numbers and does not interpret entries. Every entry is wrapped in AEAD under the room's log key, leaving only the entry type, parent epoch and size visible to the service. The log key is derived from the rejoin key. The wrapping also hides external commits, which RFC 9420 requires to be MLS public messages and which would otherwise show the joiner's credential. For each epoch, every member takes the first commit in log order that passes the public checks: signatures, countersignatures, membership rules and evidence. Every member evaluates these checks the same way, so they all select the same commit.

A malicious member could still encrypt valid path secrets to some members and garbage to others. A member that cannot process the selected commit does not pick another one. It rejoins by external commit and reports the committer to the admins. A member whose own commit lost the race resubmits its proposals in the next epoch.

A committer publishes the new GroupInfo, the ratchet tree and any Welcomes only after reading its commit back as the selected one, and tags them with its sequence number, so nobody joins an epoch that never happened.

**Detecting a lying log.** Members exchange the log head, the selected commit digest and the MLS epoch authenticator over their authenticated sessions and in room call setup, since the log itself is controlled by the service. A mismatch means the service served different logs; members stop sending in that room and report it. This detects a partition but cannot prevent one. After a service restore, members rejoin from the log, and halt only if two entries hold the same sequence.

**Joining and rejoining.** A Welcome sent to a device's mailbox carries only the MLS group secrets, the device's room access token, the rejoin key and the log sequence of the GroupInfo. The joiner fetches the ratchet tree and GroupInfo from the log, which keeps the mailbox envelope small at any room size. External joins use the GroupInfo in the log, readable with the rejoin key. The rejoin key is exported from the MLS key schedule of the most recent epoch that removed a leaf, so any removal, including of a revoked device, rotates it. Members copy rejoin keys to their own devices through account sync and the link bundle. A device with no current rejoin key, because none of its account's devices has it, needs a fresh invite.

**Access tokens.** Each member device has its own room access token. The log authority key, shared among admins inside MLS, signs requests that issue a token for a new device or revoke the tokens of removed ones. A member can rotate its own token with its current one. No mass rotation is needed, so a device that was offline during a removal keeps its access.

**Messages and retention.** A room message is encrypted once and stored once in the log. Members fetch from their last sequence and discard entries whose ciphertext hash they have already processed before handing them to MLS. Handshake entries are kept 30 days and application entries 7 days. A device that falls further behind rejoins by external commit and loses the application messages it missed, unless its account's other devices still have them. When the log grows, `RoomLog` sets the pending-wake flag of each registered mailbox, which sends at most one hint until that device syncs. Members can also send room messages directly over iroh to other members' online devices as a fast path. The log copy is authoritative, and duplicates collapse on message ID.

**Epoch rules.** An application message must use the epoch in force at its position in the log. Members buffer messages for at most three future epochs and 2,000 messages. After applying a commit that removes a leaf, members discard any later-arriving message from that leaf, even from an earlier epoch. A new member reads from the epoch they joined, since MLS gives them no keys for earlier messages. A removed member's outbox entries and room media are cancelled as soon as their removal is applied.

**Calls.** A room call is announced by a room message carrying a call ID, and members join through their authenticated sessions. Call admission checks that the peer's account is in the room roster and its device has a current leaf, and does not require both sides to be in the exact same epoch. Room generation stays as the local counter that orders one's own joins.

**Limits.** Version 1 caps rooms at 100 member devices. A compact leaf is about 8 KB, so a 100-device ratchet tree is about 800 KB in the log. Phase 0 measures commit, Welcome, GroupInfo and tree sizes and Worker cost at that size, and lowers the cap if they miss the gates.

## Delivery phases

Each phase ends with the app working end to end, even where a later phase replaces part of it. Phases 1 and 2 run without Cloudflare, so the identity and handshake work can be tested with the current system test topology. From phase 3 the system test topology runs `workerd` with the real Worker build. The web client cannot create an account, so it is unusable between phases 1 and 4; no compatibility is needed, so this is acceptable.

### 0. Protocol specification and crypto foundation

- Write `docs/protocol/` with exact encodings, contexts, transcripts, state machines and test vectors for certificates, membership rosters, freshness statements, the session handshake, linking, grants, envelopes, the compact MLS credential, room extensions and log entry wrapping.
- Create `rust/telepathy-protocol` with the suite, canonical encoding, the RFC 10073 adapter, X-Wing, HKDF derivations and BIP-39 phrases. No networking or storage; it builds for native, browser WASM and the Worker target.
- Check RFC 10073, FIPS 204 and X-Wing vectors, and cross-check the composite adapter against a second ML-DSA implementation. Fuzz every decoder.
- Measure keygen, sign and verify in release builds on desktop, Android, iOS, a browser and a deployed Worker, with malformed and maximum-size inputs. Choose native ML-DSA or WASM in the Worker based on p99 CPU.
- Build an OpenMLS spike with the chosen suite on native and in a browser. It must prove three things: Telepathy can add and check the leaf countersignature on key packages, updates, commit paths and external commits; custom group context extensions work; and a storage provider over the account store works in WASM, where OpenMLS's async storage needs `Send` futures that IndexedDB cannot give, so the browser uses an in-memory provider with transactional flushes. Pin the OpenMLS release and its draft code points.
- Extend the Cloudflare cost model with rooms.
- Send the mailbox encryption specification and the room construction for independent review, so the review runs in parallel with phases 1–5.

**Exit.** Vectors pass on all targets and malformed inputs are rejected. The OpenMLS spike passes all three checks, or the private-use composite signature scheme is scheduled before phase 8. Recorded measurements meet these gates:

- A cold session handshake verifies in under 50 ms p99 on a mid-range Android phone and in a browser.
- Worker ingress stays under 5 ms CPU p99 for the largest valid request.
- A first mailbox message fits in 32 KiB.
- A 100-device room's commit with an update path stays under 64 KiB and its Welcome under 8 KiB.

If a gate misses, the plan records the change made in response, such as a lower room cap.

### 1. Accounts, devices and local storage

- Add the Rust account store (SQLCipher on native, IndexedDB on web) with one database per account, and move accounts, contacts and settings out of Flutter preferences.
- Create an account on a native device: seed, recovery phrase screen, account root, the main device's own certificate, membership roster version 1 and a freshness statement. Restoring a phrase rebuilds the account locally; full recovery against the directory lands in phase 4.
- Replace `Profile` and `ProfilesController` with accounts, keeping several accounts per install and the prepared identity switch, now switching accounts. Fence callbacks so events from the previous account, including video state, are dropped after a switch. Update startup in [main.dart](../../lib/main.dart). Delete `set_identity(Vec<u8>)`, `generateKeys` and Peer ID validation.
- Replace `Contact` with account contacts: account ID, pinned root key, cached roster, nickname and volume. Add full contact cards as QR codes and links, and safety numbers.
- Update the CLI (`create_account`, `restore_account`, `export_contact_card`, `add_contact` with a card) and the system test variables from `peer_id` to `account_id` and `contact_card`.

**Exit.** Creating, restoring, switching and deleting accounts works on native platforms. Contacts survive restart. Tests cover a corrupt phrase, a wrong-checksum phrase, two accounts on one install and a missing secure storage key.

### 2. Authenticated sessions

- Switch to `telepathy/session/3` and add the handshake to all three connection paths before candidate handoff and `initialize_session`. Remove the `remote_id()` contact lookup in [connect.rs](../../rust/telepathy-core/src/internal/session/connect.rs) and the placeholder room contact in [bootstrap.rs](../../rust/telepathy-core/src/internal/session/bootstrap.rs). Add the accept limits to the manager iteration.
- Add privileges to sessions and check them in negotiation.
- Index sessions by account in the directory and keep glare on endpoint keys. Introduce `CallKey(account, call_id)` with per-device attempt leases across the call slot, prompts, offer continuity and the manager's dial queue, keeping `offer_id` as the per-connection continuity token. Version 1 has one attempt per call.
- Exchange roster links and freshness statements during the handshake, revalidate sessions when a roster changes or expires, and renew the freshness statement on the main device weekly with warnings on linked devices and contacts. Renewal lands here so that a phase 2 build does not expire after 60 days.
- Until phase 8, rooms hash member account IDs instead of endpoint keys, and admission requires that a room member also be a contact of the user or a room the user joined. Until phase 3, accounts resolve from full contact cards and peers.

**Exit.** Integration tests admit a valid pair in both directions and reject the following:

- a wrong expected account;
- a certificate for another endpoint;
- a revoked device;
- an expired freshness statement;
- a rolled-back roster, a forked roster, and a lower-epoch roster (ignored, with no warning);
- one bad signature component;
- a stripped suite and a reflected role;
- a proof replayed on another connection;
- an unknown account, with no signature or directory request made;
- an oversized frame, a stalled handshake, and a flood of handshakes over one relay.

A newly linked device reaches a contact whose cached roster predates it, with the directory down. A room-only peer cannot place a direct call. State-machine tests with two synthetic device attempts show winner-only release and cancel. Existing glare, room and call race tests pass with account contacts. A system test calls between two accounts.

### 3. Directory service and account resolution

- Build the Worker, `AccountDirectory`, request authentication, grants, and the roster and creation routes, with edge caching for roster heads and a WAF rate rule. Add `workerd` to the system test topology and a Wrangler deployment job.
- Add the directory client, the roster cache and refresh policy, and the dial planner. Presence arrives with the mailbox in phase 6; until then the dial order uses session history.
- Report account-level states to Flutter: resolving, dialing a device, connected to a device, unavailable, roster expired, roster conflict.

**Exit.** System tests cover a contact added by account ID alone, a directory that is unreachable while a cached roster is valid, a conflicting roster and directory rejection of a stale or forged roster. Measured requests, rows and CPU per route are recorded. Failover to a second device is tested in phase 4, once accounts can have two devices.

### 4. Device linking and recovery

- Build `telepathy/link/1`, QR linking in both display directions, account confirmation on the new device, enrollment with the possession signature, the link bundle and resumption.
- Add unlinking, self-unlink, revocation with retried mailbox shutdown, account sync key rotation, and full recovery with the authority epoch and the alert for unannounced rosters. Kept devices ask the user once to confirm a recovery they performed.
- Add the account-state backup: hourly coalesced uploads from the main device, restore during recovery, grant re-issue to restored contacts, and the contact-request window when the backup is missing or stale.
- Add cross-device account glare and the delivery dial policy for messages.
- Add linked device management to settings, and the web client's linked-only setup.
- Add a browser harness to the system tests: Chromium driven by Playwright against the Flutter web build, linked to a native CLI main device through a relay.

**Exit.** System tests cover the following:

- Linking a desktop and a web client to a main device, with the code shown on either side.
- Dialing the account and reaching the linked device while the main device is offline.
- Two accounts calling each other from different device pairs and converging on one call.
- Revoking the linked device and observing its sessions closing.
- Recovering the account on a new device and seeing the old main device's later rosters ignored.
- Recovering with no linked device kept: contacts, settings and rooms return from the backup, a contact who sends a message reaches the recovered account, and a contact added after the last backup reaches it through a contact request.
- Rejecting a backup upload with a lower version or no root signature.
- The main device staying offline until expiry, with warnings shown on the linked device.
- Rejecting a reused or expired link secret, a reflected MAC, a link code opened from outside the linking screen, and a new device declining an unexpected account.
- A web client reloading with its IndexedDB state, and two open tabs sharing one runtime.

A web client cannot create an account or become main.

### 5. Persistent 1:1 messages over direct sessions

- Add conversations, messages, per-device outbox entries, receipts and the message API in Rust, independent of calls. Remove the chat path through the call port and `ProtocolMessage::Chat`, and define stream dispatch so the message stream, control stream and video streams coexist on one session.
- Add own-device sync between online devices, history transfer during linking, and dialing every recipient device for delivery.
- Rewrite `ChatController` and the chat widgets to read conversations from Rust. Add CLI commands and events for messages.

**Exit.** Messages persist across restarts and calls. Tests cover a crash before and after acknowledgement, a lost acknowledgement, duplicate and reordered delivery, conflicting content under one ID, a recipient offline (queued until a session opens), a message from one device appearing on the sender's other device, two browser tabs, and history transfer merging with live messages without duplicates.

### 6. Mailbox and offline delivery

- Build `DeviceMailbox`, deposits, introductions, denied grants, sync, acknowledgement, expiry, presence and the hibernating WebSocket. Build prekeys, MLS key packages and claims in `AccountDirectory`, so rooms in phase 8 can add offline devices.
- Implement the reviewed mailbox encryption protocol.
- Fan out to every device of the recipient and the sender's other devices. Move account sync to the mailbox. Add R2 attachments after inline delivery is stable.
- Sync every account on an install in the background over HTTPS, including accounts that are not active in the UI, so their mail does not expire and a main device renews its freshness statement. Record each device's last sync day and prompt for revocation of devices idle for 45 days.

**Exit.** A recipient device that has uploaded prekeys goes offline. A sender who has never had a session with it deposits a first message and goes offline. The recipient comes back, and later the sender sees *delivered*. Tests cover:

- prekey exhaustion and the last-resort key;
- two senders claiming at once, and simultaneous session starts;
- partial fan-out and retry;
- a revoked recipient device, a blocked contact and a voided grant generation;
- a full mailbox and expiry;
- a replayed envelope, and a message arriving both directly and from the mailbox;
- crashes around ratchet persistence;
- loss, reordering and compromise recovery;
- quota exhaustion, which must degrade to direct delivery without losing queued mail.

Measured cost per operation matches the model within 50 percent.

### 7. Mobile push

- Register FCM on Android, and FCM with APNs forwarding on iOS for message wakeups. Store tokens in the mailbox.
- The mailbox sends a coalesced silent wakeup when mail stays unacknowledged past a short delay.
- Calls use the call invitation route: the caller records a signed, expiring invitation with its account-level call ID, and the mailbox wakes the device with a high-priority FCM message on Android and a PushKit VoIP push on iOS, which the app must report to CallKit at once. A cancel removes the invitation and sends a cancel push.
- Push the main device to renew its freshness statement when renewal is due.
- Notifications carry no content.

**Exit.** Backgrounded iOS and Android devices receive messages and calls in staged tests, including Doze. Tests cover answering, the caller cancelling before an answer, a stale invitation after expiry, and renewal from a backgrounded main device. An iOS app that the user force-quit receives no message wakeups until opened, then catches up on all queued mail.

### 8. Rooms on MLS

- Build room genesis, the compact credential and countersignature, room extensions, `RoomLog` with entry wrapping, the log authority key and per-device tokens, invites with small Welcomes, GroupInfo publication after selection, external commits for one's own devices, revoked leaf removal with carried evidence, the public-check selection rule and rejoin on failure.
- Room messages through the room log, with coalesced wakes and the direct fast path. Exchange log heads and epoch authenticators over sessions. Room calls announced by room message. Remove member-hash room identity and room details sharing, replace them with room invites, and update the room handshake and the Flutter room model to check MLS membership.

**Exit.** Tests cover the following:

- Creating a room, and inviting an account with two devices while one is offline.
- Removing a member, renaming, and handing off the admin role.
- Two admins committing in the same epoch, with every client converging on the same commit.
- Members holding different roster versions still selecting the same commit.
- An invalid commit skipped by every member.
- A commit with garbage path secrets for one member, who rejoins.
- A newly linked device joining by external commit, and a revoked device's leaf removed with evidence.
- A device returning after retention and rejoining.
- A removed member's late message discarded.
- A new member without old history.
- A service that serves different logs to two members, detected through epoch authenticators.
- A three-member room call.

Measured requests, rows and duration per room message stay within the budget for a 100-device room. The room system tests run against MLS rooms.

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
| `system-tests` | `workerd` service, a Chromium harness for the Flutter web build, account variables, linking, offline mail and MLS room scenarios. |

## New concepts

Added to [CONCEPTS.md](../CONCEPTS.md) as each phase lands: Account, Account ID, Recovery Phrase, Main Device, Linked Device, Device Certificate, Roster, Authority Epoch, Contact Card, Safety Number, Session Authentication, Session Privileges, Dial Plan, Presence Hint, Delivery Grant, Introduction, Mailbox, Outbox, Conversation, Account Sync, Account Backup, Freshness Statement, Call Key, Room ID, Room Log, Room Access Token, Rejoin Key, Telepathy Credential. Room is redefined as a persistent group with its own identity when phase 8 lands. Peer ID and Room Details are removed when their phases land.

## Risks

| Risk | Mitigation |
| --- | --- |
| Post-quantum crates are young and unaudited | Vectors, a second implementation in tests, fuzzing, one internal interface to swap providers, and review before phase 6. |
| Telepathy's own mailbox protocol has a flaw | Independent review of a written specification before code, compromise tests, and a suite ID that allows replacement. |
| Free plan limits | Edge-cached roster reads, a capped pilot, measured cost per operation in every phase, and the $5 plan before limits are near. |
| Main device offline for weeks | Weekly renewal, push-triggered renewal, warnings on linked devices and to contacts, and a 60-day freshness lifetime. Contacts lose reach to the account until it returns. |
| Seed theft | Documented limit, alerts on unannounced rosters, and a new account as the response. |
| Composite signatures are slow on low-end phones or in the browser | Certificate caching by digest, phase 0 benchmarks, and `aws-lc-rs` on native if needed. |
| iOS background limits | Push tests on real devices; mail stays queued until the app runs. |
| MLS suite and OpenMLS maturity | The PQ suites are an Internet-Draft and OpenMLS 0.10 is a release candidate. Pin versions, run the phase 0 spike in a browser, and keep room IDs stable so a suite change is an MLS ReInit. |
| Room ordering through one service | Commit selection depends only on the log, a member that cannot process the selected commit rejoins, and epoch authenticators exchanged over sessions detect a service that serves different logs. |
| Cloudflare quota exhaustion | Coalesced wakes, edge caching, a WAF rule, the paid plan for any outside pilot, and direct delivery as the fallback when the service refuses requests. |

## Research

Planning research is summarized here.

- Signal: [device linking and history transfer](https://signal.org/blog/a-synchronized-start-for-linked-devices/), [Sesame](https://signal.org/docs/specifications/sesame/), [PQXDH](https://signal.org/docs/specifications/pqxdh/), [SPQR](https://signal.org/blog/spqr/).
- [WhatsApp security whitepaper](https://www.whatsapp.com/security/WhatsApp-Security-Whitepaper.pdf): companion device certificates and signed device lists. [Matrix cross-signing](https://spec.matrix.org/latest/client-server-api/#cross-signing). [Keybase per-user keys](https://book.keybase.io/docs/teams/puk).
- [RFC 10073](https://www.rfc-editor.org/rfc/rfc10073.html) composite ML-DSA, [FIPS 204](https://doi.org/10.6028/NIST.FIPS.204), [X-Wing](https://datatracker.ietf.org/doc/html/draft-connolly-cfrg-xwing-kem-11).
- iroh: [connection exporter](https://docs.rs/iroh/1.6.0/iroh/endpoint/struct.Connection.html#method.export_keying_material), [address lookup](https://docs.iroh.computer/connecting/dns-address-lookup), [pkarr packet limits](https://docs.rs/iroh-dns/1.7.0/iroh_dns/pkarr/struct.SignedPacket.html). A pkarr packet cannot hold a composite signature, so the directory is authoritative and pkarr stays an address lookup.
- Cloudflare: [Durable Objects limits](https://developers.cloudflare.com/durable-objects/platform/limits/) and [pricing](https://developers.cloudflare.com/durable-objects/platform/pricing/), [WebSocket hibernation](https://developers.cloudflare.com/durable-objects/best-practices/websockets/), [ML-DSA in Workers](https://blog.cloudflare.com/workers-ml-kem-ml-dsa-support/).
- Rooms: [RFC 9420](https://www.rfc-editor.org/rfc/rfc9420.html), [RFC 9750](https://www.rfc-editor.org/rfc/rfc9750.html) on delivery services, [MLS PQ suites](https://datatracker.ietf.org/doc/html/draft-ietf-mls-pq-ciphersuites-08), [OpenMLS ML-DSA in the libcrux provider](https://github.com/openmls/openmls/issues/2169).
