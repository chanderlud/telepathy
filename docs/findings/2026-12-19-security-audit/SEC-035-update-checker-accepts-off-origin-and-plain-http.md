# SEC-035 — Update checker accepts off-origin and plain-HTTP release URLs and offers them to external navigation

**Final status (2026-12-22): fixed.** The app opens a fixed release page. Branch: `security-6-local-input`. Regression test: `View Release opens the release page, whatever GitHub answers` in `test/core/utils/dialog_utils_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood low: Reaching the path requires control over the body of an HTTPS response from api.github.com, which means a TLS-intercepting proxy or root the device trusts or a compromised GitHub API; no remote iroh peer, relay, DNS or Pkarr operator, or local file can influence it. Given that control the attacker also chooses tag_name, so the newer-version condition is free, and the check runs at every startup while automatic update checks are on (the default).; impact low: The effect is one navigation to an attacker-chosen URI in its system handler, and only after the user presses View Release in a dialog that promises a GitHub release page; nothing is downloaded or executed automatically. A principal who can already intercept api.github.com for this device could serve a malicious download to the browser directly, so the defect adds little beyond that precondition.) |
| Confidence | high: The validation gap remains unambiguous at update_checker.dart:74-78, the file is unchanged from the baseline, and both v55 tests reproduced acceptance through real UpdateChecker.check with only GitHub replaced by MockClient. The launchUrl sink was verified from current source and not executed. |
| Fingerprint | `update-checker:release-url-origin` |
| Review chain | found by GLM 5.4 (h44-flutter-utils) → reproduced by GLM 5.4 (v16) → final check by GLM 5.4 (f144) |
| Coverage units | `lib%2Fcore%2Futils%2Fupdate_checker.dart%23checkForUpdate :: lib%2Fcore%2Futils%2Fupdate_checker.dart%23validated%20GitHub%20html_url` |

## Where the defect is

**Root cause.** UpdateChecker.check validates html_url only for parse success and the presence of a scheme and an authority (lib/core/utils/update_checker.dart:74-78). It does not require the https scheme, the exact github.com host, or the repository's releases path, so any absolute URI with an authority is returned in AvailableUpdate.releaseUrl; showUpdateAvailableDialog then passes it to launchUrl without further checks.

**Intended behaviour.** Only the HTTPS release page of the chanderlud/telepathy repository (https://github.com/chanderlud/telepathy/releases/...) may be offered as the release page and reach the external launcher. Any other html_url must be treated like the existing 'GitHub release URL is invalid' case: check() returns a failure and no AvailableUpdate.

### Trace
- **entrypoint** `lib/core/utils/update_checker.dart` (50) — The checker awaits the response of the fixed request to https://api.github.com/repos/chanderlud/telepathy/releases/latest; the response body is the lower-trust input. No iroh peer, relay operator or local file can reach this path.
- **propagation** `lib/core/utils/update_checker.dart` (69) — body['html_url'], a string chosen by whoever produced the response, is read as releaseUrl after only a type check.
- **propagation** `lib/core/utils/update_checker.dart` (74) — Uri.tryParse(releaseUrl) followed by the hasScheme and hasAuthority checks on lines 75-78 is the only URL validation; an absolute URI on any host and with any scheme passes.
- **propagation** `lib/core/utils/update_checker.dart` (85) — When tag_name parses as newer than the installed version, the unvalidated URI is returned inside AvailableUpdate.releaseUrl.
- **propagation** `lib/app.dart` (56) — The startup check at lines 50-59, and GeneralSettingsState._checkForUpdates at lib/screens/settings/sections/general.dart:38-54 for the Settings button, passes result.availableUpdate to showUpdateAvailableDialog without inspecting releaseUrl.
- **sink** `lib/core/utils/dialog_utils.dart` (92) — After the user presses View Release, launchUrl(update.releaseUrl, mode: LaunchMode.externalApplication) at lines 92-95 hands the insufficiently validated URI to the system handler.

### Evidence
- `lib/core/utils/update_checker.dart` (35) — The request target is the constant https://api.github.com/repos/chanderlud/telepathy/releases/latest, so the response body is the only attacker-influenced input on the path.
- `lib/core/utils/update_checker.dart` (75) — The condition tests only parsedReleaseUrl == null, !hasScheme and !hasAuthority; there is no scheme allowlist, host comparison, port restriction or repository path check.
- `lib/core/utils/update_checker.dart` (85) — A newer tag_name yields UpdateCheckResult.updateAvailable(AvailableUpdate(version: tagName, releaseUrl: parsedReleaseUrl)).
- `lib/core/utils/dialog_utils.dart` (94) — LaunchMode.externalApplication is the explicit launch mode for the URI taken from update.releaseUrl at lines 92-95.
- `lib/app.dart` (59) — The automatic startup path, called from the post-frame callback at lines 33-36 and gated by automaticUpdateChecks, passes update straight to showUpdateAvailableDialog at line 59. No caller validates releaseUrl.
- `lib/screens/settings/sections/general.dart` (54) — The Settings check-for-updates path passes result.availableUpdate to the same dialog at line 54 without URL validation.
- `test/core/utils/update_checker_test.dart` (61) — The only URL-related negative test is 'returns failure for malformed release data' (missing fields); no existing test supplies a well-formed off-origin or plain-http html_url, so the missing origin control was never exercised.
- `test/sec_update_checker_release_url_test.dart` (33) — The v55 unrelated-host test again failed at this assertion because check() returned AvailableUpdate for https://example.invalid/releases/tag/v2.9.0 instead of rejecting it.
- `test/sec_update_checker_release_url_test.dart` (48) — The v55 plain-HTTP test again failed at this assertion because check() returned AvailableUpdate for http://github.com/chanderlud/telepathy/releases/tag/v2.9.0 instead of requiring HTTPS.

## Mechanism

UpdateChecker.check() still requests the fixed GitHub latest-release API URL and reads tag_name and html_url from a 200 JSON object. The only validation of html_url is Uri.tryParse plus hasScheme and hasAuthority at lib/core/utils/update_checker.dart:74-78, so a response carrying a newer tag_name and an unrelated-host or plain-http html_url produces AvailableUpdate. The automatic startup caller at lib/app.dart:50-59 and Settings caller at lib/screens/settings/sections/general.dart:38-54 pass that object unchanged to showUpdateAvailableDialog, whose View Release button hands the URI to launchUrl in externalApplication mode after a user click at lib/core/utils/dialog_utils.dart:92-95. The v55 MockClient rerun again reproduced both accepted URL classes. No download or execution is performed by source; the boundary is navigation from the expected GitHub release page to a response-chosen destination.

## Reproduction (fails on current master)

- Tests: `UpdateChecker.check release URL origin sec_update_checker_rejects_release_url_on_an_unrelated_host`, `UpdateChecker.check release URL origin sec_update_checker_rejects_plain_http_release_url`
- Files: `test/sec_update_checker_release_url_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_update_checker_release_url_test.dart
```

- Native interface and input: A party who can influence the body of the HTTPS response that the app receives from api.github.com/repos/chanderlud/telepathy/releases/latest, for example through a TLS-intercepting proxy trusted by the device or a compromised GitHub API. No iroh peer or other in-app principal can reach this path.

- Payload / fixture: `HTTP 200 body {"tag_name":"v2.9.0","html_url":"https://example.invalid/releases/tag/v2.9.0"} with installed version 2.8.1`; `HTTP 200 body {"tag_name":"v2.9.0","html_url":"http://github.com/chanderlud/telepathy/releases/tag/v2.9.0"} with installed version 2.8.1`

Observed result: Both v55 tests failed at their security assertions. The unrelated-host case at line 33 and plain-HTTP case at line 48 each produced AvailableUpdate instead of null. The minimum observed result is that check() accepts both URL classes. The launchUrl sink after a View Release click was verified from current source at dialog_utils.dart:92-95 and was not executed.

## Conditions

- No in-app principal reaches this path: not an iroh peer, contact or room member, and not a relay, DNS or Pkarr operator. The attacker must control the body of the HTTPS response the device receives from api.github.com, for example through a TLS-intercepting proxy whose root the device trusts or a compromised GitHub API.
- tag_name must parse as newer than the installed version; the same response controls tag_name, so the attacker satisfies this freely.
- The user must press View Release in the Update Available dialog; nothing is opened, downloaded or executed without that click.
- The startup check in app.dart runs only while the automaticUpdateChecks preference is on (the default); the Settings check-for-updates button reaches the same code regardless of that preference.

## Suggested fix

In UpdateChecker.check, replace the scheme-and-authority check with an allowlist: accept html_url only when its scheme is exactly https, its host is exactly github.com with no port and no userinfo, and its path starts with /chanderlud/telepathy/releases/; otherwise return the existing 'GitHub release URL is invalid' failure. Alternatively build the release page from the repository constant and tag_name instead of trusting html_url. Keep the red test as the regression test beside the existing legitimate-URL positive case.

Suggested change:

- `lib/core/utils/update_checker.dart`:

```rust
final parsedReleaseUrl = Uri.tryParse(releaseUrl);
if (parsedReleaseUrl == null ||
    parsedReleaseUrl.scheme != 'https' ||
    parsedReleaseUrl.host != 'github.com' ||
    parsedReleaseUrl.hasPort ||
    parsedReleaseUrl.userInfo.isNotEmpty ||
    !parsedReleaseUrl.path.startsWith('/chanderlud/telepathy/releases/')) {
  return _failure('GitHub release URL is invalid');
}
```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
