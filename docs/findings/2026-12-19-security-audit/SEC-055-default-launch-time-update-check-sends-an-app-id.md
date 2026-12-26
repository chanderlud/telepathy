# SEC-055 — Default launch-time update check sends an app-identifying request to GitHub that PRIVACY.md does not disclose

**Final status (2026-12-22): fixed.** `PRIVACY.md` describes the request, and the web app no longer makes it. Branch: `security-6-local-input`. Regression test: `the web app offers no update check` in `test/screens/settings/sections/general_web_test.dart`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **low** (likelihood high: Every default-configured install (no stored opt-out) makes the request on every launch on every platform; no attacker action and no precondition beyond starting the app with its default settings.; impact low: The undisclosed flow is metadata only: source IP address, request time and an application-identifying User-Agent, sent to GitHub, a well-known party that already hosts the project's releases. No profile, contact, message or key data leaves the device, and no code execution or access follows. The harm is a privacy-policy disclosure gap in a privacy-focused messenger, plus GitHub learning launch-associated network metadata of every install.) |
| Confidence | high: Every trace anchor was re-read in the worktree source; the default-on preference and the exact request (method, URL, User-Agent) were reproduced through the real PreferencesController.init and UpdateChecker.check with a dummy MockClient response; and the PRIVACY.md omission was demonstrated by the failing assertion, with the file containing zero occurrences of 'github' or 'update'. The only interpretive step is reading the generic distribution-services sentence at PRIVACY.md:3 as a scope disclaimer rather than a disclosure of this runtime request. |
| Fingerprint | `flutter-update-check-undeclared-github-launch-metadata` |
| Review chain | found by Kimi k3.1-pro (h56-final) → reproduced by GLM 5.4 (v78) → final check by Kimi k3.1-pro (f167) |
| Coverage units | `lib%2Fapp.dart%23_checkForUpdates%20post-frame%20callback%20and%20lib%2Fcore%2Futils%2Fupdate_checker.dart%23check%3A%20GET%20https%3A%2F%2Fapi.github.com%2Frepos%2Fchanderlud%2Ftelepathy%2Freleases%2Flatest%20with%20User-Agent%20Telepathy-Update-Checker%20on%20every%20launch%20while%20PreferencesController.automaticUpdateChecks%20holds%20its%20default%20%28true%29 :: The%20network%20metadata%20every%20default-configured%20install%20hands%20to%20GitHub%20at%20each%20launch%20%28IP%20address%2C%20request%20time%2C%20User-Agent%20and%20application%20identity%3B%20Origin%2FReferer%20of%20the%20official%20site%20on%20the%20wasm%20build%29%20compared%20with%20the%20recipients%20and%20metadata%20classes%20PRIVACY.md%20declares%20%28relay%2C%20DNS%20and%20Pkarr%20operators%20and%20Cloudflare%20Web%20Analytics%29` |

## Where the defect is

**Root cause.** The launch-time update check was added as a preference-gated post-frame hook that is enabled by default and hard-codes a third-party endpoint (api.github.com), but PRIVACY.md was never updated to disclose that recipient or the request. The policy's recipient list was written around the iroh transport path and the web analytics beacon, so the one hard-coded HTTP request the application itself makes is omitted, and the generic sentence about other distribution services handling data under their own policies is a scope disclaimer that does not describe an in-application runtime request.

**Intended behaviour.** The privacy policy must disclose every third party the application contacts automatically and by default: it should name GitHub as the recipient of the launch-time update check, state that the check is enabled by default, list the metadata inherent in the request (source IP address, request time, application identity via the User-Agent), point to GitHub's privacy policy, and tell users how to disable the check. Alternatively the project may make the check opt-in so that no request precedes consent, in which case the disclosure test must be updated to assert the new default; as shipped, the behaviour and the policy must agree.

### Trace
- **entrypoint** `lib/app.dart` (33) — WidgetsBinding.instance.addPostFrameCallback schedules a callback that awaits _warnIfProfilesAreSessionOnly() and then _checkForUpdates() after the first frame, with no user action required.
- **propagation** `lib/app.dart` (52) — The only guard returns when the widget is unmounted or PreferencesController.automaticUpdateChecks is false; with the default true it proceeds to UpdateChecker().check() at line 56.
- **propagation** `lib/core/utils/update_checker.dart` (45) — check() creates an http.Client, loads the installed version, and prepares the request to the fixed release URL.
- **sink** `lib/core/utils/update_checker.dart` (50) — client.get(_latestReleaseUrl) sends a GET to https://api.github.com/repos/chanderlud/telepathy/releases/latest with Accept, User-Agent: Telepathy-Update-Checker and X-GitHub-Api-Version headers; serving that request gives GitHub the source IP address and request time.

### Evidence
- `lib/controllers/preferences_controller.dart` (23) — automaticUpdateChecks = await options.getBool('automaticUpdateChecks') ?? true; an absent preference leaves the launch update check enabled.
- `lib/main.dart` (85) — The production entry constructs PreferencesController and awaits init() (line 87) before runApp (line 312); it never seeds automaticUpdateChecks, so production relies on the default true.
- `lib/mock_main.dart` (41) — Mock mode explicitly sets automaticUpdateChecks to false with the comment 'Mock mode never touches the network, including the launch update check', confirming that the production path reaches the network by default.
- `lib/app.dart` (56) — UpdateChecker().check() is invoked after the preference guard with no platform check and no consent step.
- `lib/core/utils/update_checker.dart` (35) — _latestReleaseUrl is hard-coded to https://api.github.com/repos/chanderlud/telepathy/releases/latest.
- `lib/core/utils/update_checker.dart` (54) — The request carries 'User-Agent': 'Telepathy-Update-Checker', which identifies the application to the recipient.
- `lib/screens/settings/sections/general.dart` (122) — The 'Check for updates on launch' TpSwitch (lines 126-130) is the only control; it is an opt-out that prevents later requests only after the user finds and disables it.
- `docs/solutions/best-practices/flutter-launch-update-checking.md` (61) — The project's own design note describes the hook as preference-gated with default true and lists the opt-out toggle as the only control; it does not mention any privacy disclosure.
- `PRIVACY.md` (3) — The policy covers the application and the official web deployment; the sentence that other deployments and distribution services may handle data under their own policies is a scope disclaimer about other channels, not a disclosure of an in-application runtime request to GitHub.
- `PRIVACY.md` (11) — The communications metadata disclosure names relay, DNS/Pkarr, internet and local-network operators; GitHub's update API is not named.
- `PRIVACY.md` (31) — The policy states the application code does not include developer-operated usage analytics, which a reader takes as the complete list of third-party network recipients.
- `PRIVACY.md` (33) — The only specifically named HTTP recipient is Cloudflare Web Analytics for the web deployment; the file contains no occurrence of 'github' or 'update'.
- `test/sec_update_check_privacy_disclosure_test.dart` (59) — Red test: asserts PRIVACY.md names GitHub as the recipient of the automatic launch-time update check; fails on current master with Expected: true, Actual: <false>, while the two preceding tests prove the default-on preference and the exact request to api.github.com with User-Agent Telepathy-Update-Checker.

## Mechanism

On a fresh install no automaticUpdateChecks value is stored, so PreferencesController.init sets it to true. After the first frame (and the session-only-profile warning), _TelepathyAppState._checkForUpdates passes its only guard and calls UpdateChecker().check(), which issues GET https://api.github.com/repos/chanderlud/telepathy/releases/latest with the header User-Agent: Telepathy-Update-Checker. GitHub therefore receives, on every default launch and on every platform, the source IP address, the request time, and an application-identifying User-Agent. PRIVACY.md enumerates the network recipients it knows about (relay, DNS/Pkarr, internet and local-network operators at line 11; Cloudflare Web Analytics at line 33) and states that the application code contains no developer-operated usage analytics (line 31), yet the file never mentions GitHub or an update check. The only source-visible control is the opt-out switch in Settings -> General, which takes effect only after the user finds it; no consent precedes the first default request. Reproduced by a Dart test: the default-on preference and the exact captured request both hold, and the PRIVACY.md disclosure assertion fails.

## Reproduction (fails on current master)

- Tests: `sec_update_check_is_enabled_by_default_on_a_fresh_install`, `sec_update_check_sends_app_identifying_request_to_github`, `sec_privacy_policy_discloses_github_launch_update_check`
- Files: `test/sec_update_check_privacy_disclosure_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/sec_update_check_privacy_disclosure_test.dart
```

- Native interface and input: No attacker is required. The perspective is the data subject's: a user who reads PRIVACY.md to decide whether Telepathy contacts any third party, and GitHub as the passive recipient of a launch-associated request carrying the source IP address, request time and application-identifying User-Agent.

- Payload / fixture: `An empty SharedPreferencesAsync store (InMemorySharedPreferencesAsync.empty()) holding no automaticUpdateChecks value`; `MockClient dummy response {"tag_name":"v1.0.0","html_url":"https://github.com/chanderlud/telepathy/releases/tag/v1.0.0"} with status 200, installed version '1.0.0' so the up-to-date path is taken`; `Repository file PRIVACY.md read as text`

Observed result: 2 tests passed, 1 failed. Controls passed: automaticUpdateChecks is true on an empty store, and the captured request was GET https://api.github.com/repos/chanderlud/telepathy/releases/latest with user-agent Telepathy-Update-Checker. The disclosure test failed at test/sec_update_check_privacy_disclosure_test.dart:59 with 'Expected: true / Actual: <false>' and the reason 'PRIVACY.md must name GitHub as the recipient of the automatic launch-time update check'.

## Conditions

- The installation has never stored automaticUpdateChecks=false, which is the state of every fresh or default-configured install; the opt-out in Settings -> General prevents the request only if it was set before the launch.
- None is required: the request fires from the post-frame launch hook without any user action.
- Applies on every platform TelepathyApp runs on (desktop, web, Android, iOS) because _checkForUpdates has no platform guard and http.Client() resolves per platform; if GitHub is unreachable the failure is ignored and the request is still attempted.
- GitHub (api.github.com) is the recipient and processes the request metadata under its own privacy policy, which PRIVACY.md does not direct the user to for this flow.

## Suggested fix

Make PRIVACY.md describe the launch-time update check: name GitHub (api.github.com) as the recipient, state that it is enabled by default and runs shortly after launch on all builds, list what the request reveals (source IP address, request time, application identity through the User-Agent) and that it carries no profile, contact, message or key data, link GitHub's privacy policy, and tell users how to disable it in Settings -> General. If the project prefers not to make a default request that users have not seen disclosed, change the default to opt-in (PreferencesController.init: getBool('automaticUpdateChecks') ?? false) or gate the first check behind a first-run prompt, and update the sec_ test to assert the new default; in either case the red test sec_privacy_policy_discloses_github_launch_update_check turns green once the policy names GitHub and describes the update check.

Suggested change:

- `PRIVACY.md`:

```rust
## Update checks

By default, Telepathy checks for a newer release shortly after each launch. It sends one HTTPS request to GitHub's release API (`api.github.com/repos/chanderlud/telepathy/releases/latest`) with the header `User-Agent: Telepathy-Update-Checker`. As with any HTTPS request, GitHub receives your IP address, the request time, and the application-identifying User-Agent; the request carries no profile, contact, message, attachment, or key data. GitHub processes that metadata under its own [Privacy Statement](https://docs.github.com/en/site-policy/privacy-policies/github-privacy-statement). Native and web builds behave the same way. To stop these requests, turn off **Check for updates on launch** under Settings → General; the manual **Check for updates** button makes the same request only when you press it.

```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
