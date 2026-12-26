# SEC-007 — Mutable action tags reach release artifacts and publication credentials

**Final status (2026-12-22): fixed.** Actions outside `actions/` are pinned to commits. Branch: `security-10-build`. Regression test: `test_no_third_party_action_uses_a_movable_name` in `.github/scripts/test_action_pins.py`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood low: Exploitation requires compromise or malicious change in an external action repository followed by a Telepathy release, so it is uncommon; it is not under Telepathy's direct control.; impact high: Compromised action code in the publish or deploy job can execute with the release write token or the Cloudflare deployment credential, and can alter published release assets that users install.) |
| Confidence | high: Both target workflows were read in full at source HEAD 932bdfc3, including artifact production, publication and deployment credentials. The diff contains no action-pinning change, and the committed test independently reran red with all 18 mutable refs. |
| Fingerprint | `github-actions:mutable-release-refs` |
| Review chain | reproduced by abliteration large-v2 (v18) → final check by GLM 5.4 (f148) |
| Coverage units |  |

## Where the defect is

**Root cause.** External actions that produce release assets or receive publication and deployment credentials are referenced by mutable tags (deep-soft/Inno-Setup-Action@v1.2.2, softprops/action-gh-release@v2, cloudflare/wrangler-action@v3, and other external refs in the same workflows) instead of full commit SHAs, so the code executed at release time is chosen by the external repositories rather than pinned by Telepathy.

**Intended behaviour.** Every external action in workflows that produce release artifacts or hold release-publication or deployment authority must be pinned to an immutable full 40-character commit SHA, so that a tag retarget in an external repository cannot change the code executed during a Telepathy release.

### Trace
- **entrypoint** `.github/workflows/build-flutter.yml` (221) — A tag build executes deep-soft/Inno-Setup-Action@v1.2.2, whose implementation is selected by a mutable external tag.
- **propagation** `.github/workflows/build-flutter.yml` (227) — The action's installer output is renamed to telepathy-windows-x64.exe at line 227 for upload with the CI artifacts.
- **propagation** `.github/workflows/release.yml` (87) — The release job downloads the artifacts produced by the validated CI run, including the installer produced by the mutable action.
- **sink** `.github/workflows/release.yml` (207) — softprops/action-gh-release@v2 publishes the resulting dist files as release assets after provenance attestation, without an immutable binding to the installer action's source revision.

### Evidence
- `.github/workflows/build-flutter.yml` (221) — The installer action uses tag v1.2.2 rather than a full commit SHA.
- `.github/workflows/release.yml` (207) — softprops/action-gh-release@v2 is mutable and receives GITHUB_TOKEN at line 213 in a contents:write job.
- `.github/workflows/release.yml` (237) — cloudflare/wrangler-action@v3 is mutable and receives the Cloudflare API credential and account identifier at lines 239-240.
- `.github/workflows/release.yml` (51) — The gate resolves and compares the Telepathy source tag and CI SHA, but performs no corresponding immutable resolution of external action code.
- `test/architecture/sec_github_action_refs_test.dart` (47) — Red test asserts every external uses ref in build-flutter.yml and release.yml is pinned to a 40-character commit SHA; it fails listing 18 mutable refs including all three privileged actions.

## Mechanism

The tag build and release workflows reference external actions by mutable tags rather than full commit SHAs. deep-soft/Inno-Setup-Action@v1.2.2 executes while producing the Windows installer, and that installer is uploaded with the CI artifacts and later published as a release asset. softprops/action-gh-release@v2 executes in the publish job with a write-scoped GITHUB_TOKEN, and cloudflare/wrangler-action@v3 executes in the deploy job with the Cloudflare API token and account identifier. If a maintainer of one of those action repositories (or an attacker who compromises one) retargets the referenced tag, the next tag build or release run executes the changed code without any commit to Telepathy. The workflow's source-SHA and CI-run checks authenticate the Telepathy revision but do not bind external action implementations. The release.yml gate at lines 45-54 resolves the Telepathy tag against its remote and compares it to the CI head SHA; no corresponding immutable resolution exists for action code.

## Reproduction (fails on current master)

- Test: `sec_github_actions_immutable_external_refs`
- Files: `test/architecture/sec_github_action_refs_test.dart`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
flutter test --no-pub test/architecture/sec_github_action_refs_test.dart
```

- Native interface and input: An external action repository maintainer (or an attacker who compromises that repository) who can move the tag that Telepathy's release workflows reference.

- Payload / fixture: `Retarget the v1.2.2 tag of deep-soft/Inno-Setup-Action to a new commit before the next Telepathy tag build`; `Retarget the v2 tag of softprops/action-gh-release before the next Telepathy release run`; `Retarget the v3 tag of cloudflare/wrangler-action before the next Telepathy release run`

Observed result: The recorded regression test exited 1 with Expected: empty and 18 mutable external refs. They include build-flutter.yml:221 deep-soft/Inno-Setup-Action@v1.2.2, release.yml:207 softprops/action-gh-release@v2, and release.yml:237 cloudflare/wrangler-action@v3. The publish and deploy credential handoffs remain at release.yml:213 and 239-240.

## Conditions

- A maintainer of, or an attacker with control over, an external action repository (deep-soft/Inno-Setup-Action, softprops/action-gh-release, or cloudflare/wrangler-action) must retarget the referenced tag; ordinary Telepathy contributors cannot trigger this alone.
- A release must run after the tag retarget: a tag build for the installer path, a workflow_run-triggered release for the publish path.
- The effect depends on the external tag moving between the owner's review of the workflow and the affected release run.

## Suggested fix

Pin every external action used by the tag build and release workflows to a full 40-character commit SHA, and keep them pinned through Dependabot or an equivalent reviewable update path. The committed test enforces this property once the refs are pinned.

The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
