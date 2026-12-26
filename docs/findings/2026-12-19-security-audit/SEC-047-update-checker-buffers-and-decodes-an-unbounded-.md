# SEC-047 — Update checker buffers and decodes an unbounded GitHub release response

**Final status (2026-12-22): closed without a change.** Accepted risk. The response has no size limit, but it comes from one trusted host within ten seconds.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Requires control of the api.github.com response as seen by the client: a trusted TLS interception path, CA or DNS compromise, or GitHub-side control. No telepathy peer, relay, DNS or Pkarr operator can reach this path, and TLS to GitHub otherwise protects it.; impact low: Availability only. Client memory grows with the response (raw bytes, decoded string, JSON object) and an oversized version string reaches the dialog; the worst case is the app process or browser tab being killed, recovered by a restart while the attacker stays on path. No confidentiality or integrity effect.) |
| Confidence | high: Every trace and evidence line was verified against the worktree source and against package:http 1.6.0 (Response.fromStream buffers with stream.toBytes()), and the defect was reproduced through the public UpdateChecker.check API by two failing tests in commit 890a595f. The 10 s time bound is the only control that limits the effect in practice. |
| Fingerprint | `flutter-update-checker-unbounded-release-response` |
| Review chain | found by Kimi k3.1-pro (h50-web-flutter) → reproduced by GLM 5.4 (v73) → final check by Kimi k3.1-pro (f162) |
| Coverage units | `lib%2Fcore%2Futils%2Fupdate_checker.dart%23latest-release%20response%20buffering%20and%20JSON%20parsing :: api.github.com%20response%20bytes%20to%20Dart%20heap%2C%20decoded%20metadata%2C%20logs%2C%20and%20update%20dialog` |

## Where the defect is

**Root cause.** lib/core/utils/update_checker.dart:50-63 relies on the buffered Client.get API and then response.body/jsonDecode, so heap use grows with the response size before any validation runs. There is no Content-Length check, no streamed read with a byte cap, and no length bound on the accepted tag_name/html_url; the 10 s Future.timeout is a time bound only.

**Intended behaviour.** The checker reads the release response as a stream with an explicit byte limit (for example 1 MiB, well above any real GitHub release object whose body is capped at 125,000 characters), stops reading and returns a failure once the limit is exceeded, and bounds the tag_name and html_url lengths it accepts.

### Trace
- **entrypoint** `lib/app.dart` (56) — The post-frame callback registered in initState (lines 33-36) calls UpdateChecker().check() when PreferencesController.automaticUpdateChecks is true, which is the default.
- **propagation** `lib/core/utils/update_checker.dart` (50) — client.get(_latestReleaseUrl, headers).timeout(10 s): package:http BaseClient.get goes through _sendUnstreamed and Response.fromStream, which awaits stream.toBytes() and buffers the whole body with no limit before the future completes.
- **sink** `lib/core/utils/update_checker.dart` (63) — jsonDecode(response.body) materializes the complete decoded string and JSON value on the heap; the HTTP status check (line 59) and shape checks run only after the full body has been buffered.

### Evidence
- `lib/controllers/preferences_controller.dart` (23) — automaticUpdateChecks falls back to true (line 24), so the startup check runs without any user action.
- `lib/screens/settings/sections/general.dart` (43) — GeneralSettingsState._checkForUpdates calls UpdateChecker().check() with the default client for the manual Settings check, the second affected call site.
- `lib/core/utils/update_checker.dart` (57) — .timeout(const Duration(seconds: 10)) bounds elapsed time only; it is not a byte limit, and on the default client path buffering only stops afterwards because finally calls IOClient.close(), which is close(force: true).
- `lib/core/utils/update_checker.dart` (59) — The HTTP status check runs after client.get has returned the fully buffered response.
- `lib/core/utils/update_checker.dart` (63) — response.body and jsonDecode decode and parse the complete body with no size or nesting limit.
- `lib/core/utils/update_checker.dart` (68) — tag_name is accepted as a String of any length; html_url likewise.
- `lib/core/utils/dialog_utils.dart` (77) — update.version is interpolated into the update dialog Text with no length bound.
- `test/sec_update_checker_response_bound_test.dart` (73) — Failing assertion of sec_update_checker_rejects_oversized_release_response: a body over 1 MiB is accepted as update v999.0.0.
- `test/sec_update_checker_response_bound_test.dart` (87) — Failing assertion of sec_update_checker_stops_reading_at_release_response_limit: 2,031,727 bytes were buffered, above the 1 MiB plus one 64 KiB chunk bound.

## Mechanism

UpdateChecker.check fetches the fixed endpoint https://api.github.com/repos/chanderlud/telepathy/releases/latest through http.Client.get, which buffers the entire response before returning (package:http 1.6.0: BaseClient.get -> _sendUnstreamed -> Response.fromStream awaits stream.toBytes() with no limit), then decodes response.body to a string and jsonDecode to an object. No byte limit exists anywhere on the path; the status and shape checks only run after the full body is in memory. The only resource control is Future.timeout(10 s), which bounds time, not bytes. The check runs automatically on every startup by default and manually from Settings. A party who controls the api.github.com response the client receives can make each check buffer and decode an arbitrarily large body, and an oversized tag_name reaches the update dialog. Reproduced offline with a local fake client: a 2,031,727-byte body was consumed in full and accepted as update v999.0.0.

## Reproduction (fails on current master)

- Tests: `sec_update_checker_rejects_oversized_release_response`, `sec_update_checker_stops_reading_at_release_response_limit`
- Files: `test/sec_update_checker_response_bound_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_update_checker_response_bound_test.dart
```

- Native interface and input: An actor who can substitute the latest-release response that the victim's client receives from api.github.com (trusted TLS interception, CA or DNS compromise, or GitHub-side control), targeting every client with automatic update checks enabled.

- Payload / fixture: `HTTP 200 with body {"tag_name":"v999.0.0","html_url":"https://github.com/chanderlud/telepathy/releases/tag/v999.0.0","padding":"xxxx..."} padded to 2,031,727 bytes and streamed in 64 KiB chunks by a l`

Observed result: sec_update_checker_rejects_oversized_release_response failed: Expected: true, Actual: <false> - 'a release response larger than 1048576 bytes must be rejected, but the checker accepted it as v999.0.0'. sec_update_checker_stops_reading_at_release_response_limit failed: Expected: a value less than or equal to <1114112>, Actual: <2031727> - 'the checker buffered 2031727 bytes of release metadata; it must stop reading within one chunk of 1048576 bytes'.

## Conditions

- The attacker must control the body the client receives from the fixed endpoint api.github.com: a TLS interception path with a root the device trusts (corporate or antivirus MITM proxy), a CA or DNS compromise, or GitHub-side control. Peers, relay, DNS and Pkarr operators cannot reach this path.
- Automatic checks are on by default (shared_preferences automaticUpdateChecks ?? true), so the request goes out on every app start; the manual Settings check is also affected.
- Buffering is time-bounded rather than byte-bounded: on the default client path the 10 s Future.timeout reaches finally and IOClient.close() calls close(force: true), so the body is limited to what the server can push in 10 s; a fast server or link pushes gigabytes within that window.

## Suggested fix

Replace the buffered Client.get with client.send and read the StreamedResponse in chunks under an explicit byte cap (1 MiB is far above any real GitHub release object), cancelling the stream and returning a failure once the cap is exceeded; reject early on an oversized Content-Length; bound the accepted tag_name and html_url lengths; keep the 10 s timeout and apply it to the stream as well.

Suggested change:

- `lib/core/utils/update_checker.dart`:

```rust
// new import: dart:typed_data (BytesBuilder); dart:convert is already imported
const int _maxReleaseResponseBytes = 1024 * 1024; // far above any real release object
const int _maxTagLength = 64;
const int _maxReleaseUrlLength = 2048;

  Future<UpdateCheckResult> check() async {
    final client = _client ?? http.Client();

    try {
      final installedVersion = await _installedVersion();
      final request = http.Request('GET', _latestReleaseUrl)
        ..headers.addAll(const {
          'Accept': 'application/vnd.github+json',
          'User-Agent': 'Telepathy-Update-Checker',
          'X-GitHub-Api-Version': '2022-11-28',
        });
      // Streamed request instead of Client.get, so the body is never buffered wholesale.
      final response =
          await client.send(request).timeout(const Duration(seconds: 10));

      if (response.statusCode != 200) {
        return _failure('GitHub API returned HTTP ${response.statusCode}');
      }
      final contentLength = response.contentLength;
      if (contentLength != null && contentLength > _maxReleaseResponseBytes) {
        return _failure('GitHub API response is too large');
      }

      // Read under a byte cap. Leaving `await for` by return cancels the
      // subscription, so a server cannot keep streaming after the cap is hit.
      final body = BytesBuilder(copy: false);
      await for (final chunk
          in response.stream.timeout(const Duration(seconds: 10))) {
        if (body.length + chunk.length > _maxReleaseResponseBytes) {
          return _failure('GitHub API response is too large');
        }
        body.add(chunk);
      }

      final decoded = jsonDecode(utf8.decode(body.takeBytes()));
      if (decoded is! Map<String, dynamic>) {
        return _failure('GitHub API returned an unexpected response');
      }

      final tagName = decoded['tag_name'];
      final releaseUrl = decoded['html_url'];
      if (tagName is! String ||
          releaseUrl is! String ||
          tagName.length > _maxTagLength ||
          releaseUrl.length > _maxReleaseUrlLength) {
        return _failure('GitHub release data is missing required fields');
      }

      // From Uri.tryParse(releaseUrl) through the result construction and the
      // `finally { if (_client == null) client.close(); }` block, keep lines
      // 74-94 of the current file unchanged.
      // ...

```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
