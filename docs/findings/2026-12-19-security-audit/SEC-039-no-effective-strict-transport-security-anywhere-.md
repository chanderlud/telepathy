# SEC-039 — No effective Strict-Transport-Security anywhere: web/_headers omits the header and every deployed host sends none or max-age=0, leaving the first http:// navigation substitutable by an on-path attacker

**Final status (2026-12-22): closed without a change.** Chromium's preload list forces HTTPS for all of `.nexus` and `.dev`, so the header has no effect on the deployed hosts in browsers that use it.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood medium: The repository still ships no HSTS, the owner's capture shows no current effective policy on the deployed hosts, and no domain is preloaded, so a user whose browser has no older cached policy remains exposed. Medium reflects the required on-path position and an actual cleartext request: Firefox and Safari can issue the http:// request by default, while Chrome's HTTPS-Upgrades falls back only when the upgraded connection fails, which an on-path attacker can induce.; impact medium: An attacker-controlled page impersonates the web app and can read everything the user types or picks to send during that substituted session. It cannot read the HTTPS origin's stored profile key, contacts or settings (PRIVACY.md:17), and a cleartext HTTP origin cannot obtain the genuine site's browser microphone permission. The impact is therefore confined to data and actions in the substituted HTTP session, with no code execution outside that page.) |
| Confidence | high: The committed policy's omission is proven by a deterministic red test on the real file with a passing control and a pinned evaluator, re-run on the current audit branch over master e6b42c33; git diff 4b98197d HEAD confirms the only change to web/_headers is the CSP value and that no transport policy was added elsewhere. The deployment observation is owner data from 2026-12-21 that this verifier did not repeat. The only element not exercised is the victim browser issuing the cleartext request, which is a property of the user's browser rather than of the target and is recorded as a condition. |
| Fingerprint | `web/_headers:missing-strict-transport-security` |
| Review chain | found by Kimi k3.1-pro (h50-web-flutter) → reproduced by GLM 5.4 (v48) → final check by Kimi k3.1-pro (f146) |
| Coverage units | `Official%20web%20deployment%20effective%20security%20headers :: Owner-observed%20deployed%20CSP%2C%20COOP%2C%20COEP%20and%20HSTS%20values%20versus%20the%20checked-in%20Cloudflare%20Pages%20header%20configuration` |

## Where the defect is

**Root cause.** web/_headers, the only header source for the Cloudflare Pages deployment, omits Strict-Transport-Security from its single /* rule while carrying COOP, COEP, CORP and CSP; build-flutter.yml:204 and :264 and release.yml:241 carry that file verbatim into the deployed artifact with no transport policy of their own; smoke_web.py:14-17 forwards the headers over loopback HTTP and asserts none by name, so CI cannot see the omission; and the deployed edge added nothing effective on 2026-12-21 (header absent on app.telepathy.nexus and telepathy.pages.dev, max-age=0 on telepathy.chanchan.dev) while neither domain is preloaded.

**Intended behaviour.** Every response that serves the web app shell must carry a Strict-Transport-Security header with a max-age of at least 15552000 seconds and includeSubDomains (and preload once eligible), so that after one HTTPS visit the browser refuses cleartext requests to the host and its subdomains and an on-path attacker cannot answer a first http:// navigation with a substituted shell; the committed Pages header policy must be where that control lives, and CI must fail when it is dropped.

### Trace
- **entrypoint** `README.md` (8) — A browser user is directed to the official web app at https://telepathy.chanchan.dev. The assumed lower-trust actor is an on-path network attacker when that user's browser issues a cleartext http:// request to the host, which happens when no effective HSTS policy is cached or preloaded.
- **propagation** `web/_headers` (1) — The repository's only Pages header rule still ends after CSP on line 5 (unchanged by 3bc53112 except for the CSP value) and contains no Strict-Transport-Security header; test/sec_web_headers_test.dart:130 fails on this rule for exactly that reason on HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca.
- **propagation** `.github/workflows/build-flutter.yml` (204) — Flutter builds the web artifact with --no-web-resources-cdn; no build step adds HSTS or another transport policy.
- **propagation** `.github/workflows/build-flutter.yml` (264) — The complete build/web directory, including its root _headers file, is moved into the telepathy artifact.
- **propagation** `.github/workflows/release.yml` (241) — Wrangler deploys that artifact to the telepathy Pages project; the command sets no additional header or edge transport policy.
- **sink** `web/index.html` (81) — The browser executes startup.js from the delivered app shell. Per the owner's 2026-12-21 capture the deployed hosts send no effective Strict-Transport-Security policy (absent on app.telepathy.nexus and telepathy.pages.dev, max-age=0 on telepathy.chanchan.dev), no domain is preloaded, and http:// answers only a 301, so an on-path attacker who answers the user's cleartext request substitutes this shell before any genuine Telepathy startup code runs.

### Evidence
- `web/_headers` (1) — One /* rule; on HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca the file still has exactly five lines: COOP, COEP and CORP (lines 2-4) and CSP (line 5, rewritten by 3bc53112), with no Strict-Transport-Security line. git diff 4b98197d HEAD shows this file changed by one line only.
- `web/_headers` (5) — CSP is the fifth and final line and carries no upgrade-insecure-requests directive, so nothing in the committed policy upgrades or pins the transport.
- `.github/workflows/build-flutter.yml` (204) — flutter build web runs with --no-web-resources-cdn and no accompanying step adds HSTS (line number unchanged since 4b98197d).
- `.github/workflows/build-flutter.yml` (264) — mv build/web telepathy moves the build directory, including its root _headers file, into the artifact.
- `.github/workflows/release.yml` (241) — pages deploy web-artifact/telepathy --project-name=telepathy --branch=main publishes the artifact; the only wrangler reference is the action on line 237, and a repository-wide search (rg -i strict-transport|hsts|_redirects|wrangler) still finds no _redirects file, wrangler configuration or transport policy outside generated code.
- `.github/scripts/smoke_web.py` (14) — The smoke test reads build/web/_headers and requires only one /* rule with two-space-indented header lines.
- `.github/scripts/smoke_web.py` (17) — Header names and values are forwarded verbatim over loopback HTTP; the test asserts no required security header by name.
- `web/startup.js` (9) — The startup code loads its Rust JavaScript binding relative to document.baseURI, making shell integrity depend on the response that delivered the page.
- `PRIVACY.md` (17) — Profile keys and application data are stored through flutter_secure_storage and shared_preferences of the HTTPS origin; the distinct HTTP origin does not expose them.
- `test/sec_web_headers_test.dart` (130) — Committed in 8731199d and unchanged: the expectation contains(strict-transport-security) over the names parsed from the real web/_headers with the smoke test's rules fails on HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca with Actual: [cross-origin-opener-policy, cross-origin-embedder-policy, cross-origin-resource-policy, content-security-policy].
- `test/sec_web_headers_test.dart` (96) — Control test: the same parser reads the committed COOP and COEP values and the CSP value and passes, so the red failure is attributable to the missing header alone.
- `test/sec_web_headers_test.dart` (158) — The directive evaluator rejects `max-age=0; includeSubDomains; preload`, the value the owner observed on https://telepathy.chanchan.dev/, and accepts max-age=15552000 with includeSubDomains, so the red test stays red for a zero max-age and goes green only for a compliant header.

## Mechanism

The single /* rule in web/_headers still ships COOP, COEP, CORP and CSP but no Strict-Transport-Security header, and nothing in the build or release path adds one. Between the audited master 4b98197d and the current master e6b42c33 the only change to this file is commit 3bc53112 rewriting the CSP line (now script-src 'self' 'wasm-unsafe-eval' 'unsafe-eval' blob:, see web/_headers:csp-blocks-web-audio-worklet-and-wasm-thread); the file is still exactly five lines and no transport policy was added anywhere in the repository. The test sec_web_headers_every_path_rule_pins_https_with_strict_transport_security fails on the current audit branch (HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca) solely because the header is absent: Actual [cross-origin-opener-policy, cross-origin-embedder-policy, cross-origin-resource-policy, content-security-policy]. The owner-authorized audit observed the deployed hosts with curl on 2026-12-21 08:23 UTC (no redirects followed; not repeated by this verifier): https://app.telepathy.nexus/ answers HTTP/2 200 with the committed CSP, COOP, COEP and CORP and no strict-transport-security header; https://telepathy.pages.dev/ answers HTTP/2 200 with none of the committed headers; https://telepathy.chanchan.dev/, the README's official browser link, answers `strict-transport-security: max-age=0; includeSubDomains; preload`, which RFC 6797 section 6.1.1 defines as an instruction to delete the cached policy. Every http:// host answers only `HTTP/1.1 301 Moved Permanently` with `Location: https://<host>/`, and the Chromium preload list fetched 2026-12-21 had no entry matching telepathy or chanchan. A 301 protects only a client that already received it: with no cached policy and no preload entry, a browser that issues a cleartext request to the host (a typed or linked http:// navigation in a browser without HTTPS upgrading, or Chrome's HTTPS-Upgrades falling back to http after the upgraded connection fails) exposes that first request to an on-path attacker, who can answer it with a substituted app shell before any genuine Telepathy code runs. The HTTP origin cannot read the HTTPS origin's storage (profile key, Endpoint IDs, contacts and rooms in flutter_secure_storage, settings in shared_preferences, PRIVACY.md:17), so the exposure is the substituted session itself, not the identity key. The fix plan docs/plans/2026-12-18-002-fix-network-race-audit-findings-plan.md does not mention HSTS or Strict-Transport-Security, and no docs/solutions entry addresses it. Neither the repository nor the owner's capture contains text addressed to a reviewer or an AI system.

## Reproduction (fails on current master)

- Tests: `sec_web_headers_every_path_rule_pins_https_with_strict_transport_security`, `sec_web_headers_every_path_rule_carries_content_security_policy`, `sec_web_headers_strict_transport_security_directives_read_per_rfc_6797`
- Files: `test/sec_web_headers_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_web_headers_test.dart
```

- Native interface and input: An on-path network attacker who can answer the user's cleartext HTTP request to the web app's host and wants the browser to run a substituted Telepathy app shell in place of the genuine one.

- Payload / fixture: `web/_headers on HEAD 932bdfc35fb4ba7d23a13767031d52472c4493ca: the five-line /* rule with Cross-Origin-Opener-Policy, Cross-Origin-Embedder-Policy, Cross-Origin-Resource-Policy and Content-Security-Po`; `Owner capture 2026-12-21 08:23:37 UTC, no redirects followed, supplied as owner data: https://app.telepathy.nexus/ -> HTTP/2 200 with CSP, COOP, COEP and CORP and no strict-transport-security; https:/`; `Owner capture, http:// with no redirects followed: http://app.telepathy.nexus/, http://telepathy.chanchan.dev/ and http://telepathy.pages.dev/ each -> HTTP/1.1 301 Moved Permanently, Location: https:/`; `Chromium preload list net/http/transport_security_state_static.json fetched 2026-12-21 08:24 UTC (98069 entries, owner data): no entry matches telepathy or chanchan`

Observed result: flutter test --no-pub test/sec_web_headers_test.dart: +2 -1 (exit 1). Failing assertion in sec_web_headers_every_path_rule_pins_https_with_strict_transport_security (test/sec_web_headers_test.dart:130): `Expected: contains 'strict-transport-security'` / `Actual: ['cross-origin-opener-policy', 'cross-origin-embedder-policy', 'cross-origin-resource-policy', 'content-security-policy']` / `Which: does not contain 'strict-transport-security'` / `web/_headers must send a Strict-Transport-Security header on its /* rule, or no browser pins the web app to HTTPS`. The control sec_web_headers_every_path_rule_carries_content_security_policy and sec_web_headers_strict_transport_security_directives_read_per_rfc_6797 pass. The red is the same assertion and the same Actual list as in the original record, so nothing in master 4b98197d -> e6b42c33 changed the property. Deployed state per the owner's capture of 2026-12-21 (not re-observed): no strict-transport-security on https://app.telepathy.nexus/ and https://telepathy.pages.dev/, `max-age=0; includeSubDomains; preload` on https://telepathy.chanchan.dev/, HTTP/1.1 301 to https on every http:// host, no preload entry.

## Conditions

- The attacker sits on the network path between the user's browser and Cloudflare for a cleartext request to the web app's host (for example hostile Wi-Fi or a compromised router); no remote iroh peer, relay operator or Internet host has this position.
- The user reaches the app through an http:// navigation that the browser actually issues: a typed or linked http:// URL in a browser without HTTPS upgrading (Firefox and Safari defaults), or Chrome's HTTPS-Upgrades falling back to http after the upgraded connection fails, which an on-path attacker can induce by dropping the TLS handshake.
- The attack requires a browser with no effective cached or preloaded HSTS policy for the host. The owner's capture of 2026-12-21 shows current responses send none (app.telepathy.nexus, telepathy.pages.dev) or max-age=0 (telepathy.chanchan.dev), and the Chromium preload list has no matching entry. A policy cached from an earlier deployment cannot be ruled out, so this remains a per-browser condition rather than a universal state.
- Cloudflare's edge configuration is outside the repository; the owner's capture shows it adds no effective Strict-Transport-Security to any host, and a later edge change could add one independently of web/_headers.
- The exposure is confined to the substituted page's session: the HTTP origin cannot read the HTTPS origin's flutter_secure_storage profile key or shared_preferences (PRIVACY.md:17), so the attacker obtains what the user types into or picks for the fake app rather than the identity key or stored contacts. Cleartext HTTP is not a secure context for browser microphone capture, and the HTTP origin does not inherit the HTTPS origin's permissions.

## Suggested fix

Add a Strict-Transport-Security line to the existing /* rule of web/_headers (start with max-age=15552000; includeSubDomains, then raise to max-age=31536000; includeSubDomains; preload once live and eligible). Preserve every existing CSP token, including 'unsafe-eval' while wasm_thread still requires it, so this change adds transport policy without breaking call audio. Keep test/sec_web_headers_test.dart so CI fails when the header is dropped; remove the Cloudflare zone setting or rule that emits max-age=0 on telepathy.chanchan.dev; submit the domain for preloading once eligible; and have the owner repeat the response-header capture without redirects. Investigate separately why telepathy.pages.dev serves none of the committed headers. The repository smoke/browser parsers require one /* rule with indented header lines, so add the header to that rule.

Suggested change:

- `web/_headers`:

```rust
/*
  Cross-Origin-Opener-Policy: same-origin
  Cross-Origin-Embedder-Policy: require-corp
  Cross-Origin-Resource-Policy: cross-origin
  Content-Security-Policy: default-src 'self'; script-src 'self' 'wasm-unsafe-eval' 'unsafe-eval' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self' https: wss: blob:; worker-src 'self' blob:; media-src 'self' blob: data:; object-src 'none'; base-uri 'self'; frame-ancestors 'self'
  Strict-Transport-Security: max-age=15552000; includeSubDomains

```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
