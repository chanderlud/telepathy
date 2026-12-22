# SEC-010 — Release tag name is text-substituted into a bash script in the only job holding id-token:write

**Final status (2026-12-22): fixed.** A script takes the tag as an argument. Branch: `security-10-build`. Regression test: `test_shell_syntax_in_a_tag_is_only_text` in `.github/scripts/test_package_release.py`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: RED on `21d7caa0 (origin/master after PRs #140 #141 #144 #145; first pass audited 4b98197d, incremental pass merged that master into the audit branch)`** — the fail-first test below fails until the fix lands.

| | |
|---|---|
| Severity | **medium** (likelihood low: Requires push access to v* tags on the repository, which the workflow already treats as release authorization; in GitHub's default configuration that means a collaborator with write access, and whether any lower role can push tags is not visible in source. The host must also accept the ref bytes, which git's ref-name rules permit.; impact medium: Arbitrary command execution in publish_release, the only job holding id-token: write and attestations: write, which a tag pusher's commit cannot reach through CI (contents: read). The blast radius is confined to that signing identity and the contents: write token the attacker already holds; no additional secret is reachable from the job and the practical value of minted OIDC tokens depends on external trust not visible in source.) |
| Confidence | high: The sink is reproduced by a committed red test that executes the real workflow step under the runner's documented bash -e rendering, red again in the v52 rerun on an unchanged release.yml; the trigger chain (tag push -> CI on v* tags -> workflow_run -> gate) and the permission delta (CI contents: read vs publish_release id-token: write) are both source-visible, and git accepts the payload as a ref name. Only host-side acceptance of the exact ref bytes was not exercised, per the no-network rule. |
| Fingerprint | `release:tag-shell-interpolation` |
| Review chain | found by GLM 5.4 (h51-ci-bridge) → also reported by h21-ci (kimi-code/k3.1-pro), final critic wave → reproduced by GLM 5.4 (v17) → final check by Kimi k3.1-pro (f142) |
| Coverage units | `.github%2Fworkflows%2Frelease.yml%23attest-build-provenance :: .github%2Fworkflows%2Frelease.yml%23attestation%20subject%20binding` |

## Where the defect is

**Root cause.** The workflow treats the tag as a shell-safe value after checking only its v prefix and target SHA, then places ${{ needs.checks_passed.outputs.tag }} (line 96) and ${{ steps.version.outputs.version }} (line 112) directly inside run: scripts. GitHub Actions performs raw text substitution of expressions before the shell parses the script, so the tag's bytes become shell syntax; the version step also lacks set -euo pipefail and a strict release-version check that would reject a malformed ref.

**Intended behaviour.** Only a strictly validated release version reaches the publish shell: the tag must match a strict release pattern at the gate, and the workflow passes the tag and the derived version to scripts through env: values that bash reads as data ("$TAG"), never through inline expression interpolation, so a tag name can never be parsed as shell commands.

### Trace
- **entrypoint** `.github/workflows/release.yml` (26) — A completed CI run with conclusion success, event push and head_branch starting with v enters the gate; CI (ci.yml lines 3-7) runs on push: tags: v*, so pushing a tag at a CI-passing commit reaches this point. No tag syntax is constrained.
- **propagation** `.github/workflows/release.yml` (43) — TAG (github.event.workflow_run.head_branch, set via env at line 37) is checked only for the v prefix; inside this step the value is used quoted and is safe.
- **propagation** `.github/workflows/release.yml` (54) — The remotely resolved tag target must equal the CI head SHA; this binds the commit but places no constraint on the tag's characters.
- **propagation** `.github/workflows/release.yml` (56) — echo "tag=$TAG" exports the tag unchanged to GITHUB_OUTPUT; line 30 surfaces it as needs.checks_passed.outputs.tag.
- **sink** `.github/workflows/release.yml` (96) — tag="${{ needs.checks_passed.outputs.tag }}" is text-substituted before bash parses the script, so $(...) inside the double quotes executes with the job's id-token: write, attestations: write and contents: write token.

### Evidence
- `.github/workflows/release.yml` (73) — publish_release declares contents: write, actions: read, id-token: write and attestations: write (lines 73-78); it is the only job under .github/workflows with id-token or attestations.
- `.github/workflows/release.yml` (112) — VER=${{ steps.version.outputs.version }} is a second, unquoted interpolation of the tag-derived value under set -eux, so a tag carrying ; or | with ${IFS} as whitespace also executes here.
- `.github/workflows/release.yml` (200) — The job then runs actions/attest-build-provenance@v2 over dist/* (lines 200-204) and uploads to the GitHub release with the write token (206-213); the injected command runs before and alongside these.
- `.github/workflows/ci.yml` (6) — CI triggers on push: branches: [master], tags: ['v*'] (lines 3-7), so a tag push produces the event == push CI run with head_branch equal to the tag name that the gate requires. Unchanged since 4b98197d.
- `.github/workflows/ci.yml` (14) — CI is capped at permissions: contents: read (lines 14-15), and build-flutter.yml line 12 is likewise contents: read. Code a tag pusher controls through the tagged commit therefore never obtains id-token: write, which the injected command does.
- `rust/telepathy-core/tests/core_integration_test/sec/sec_release_tag_shell_injection.rs` (239) — Red test payload v$(touch${IFS}release_tag_marker: git check-ref-format accepts it as a ref name, and the test shows the real step creates the marker under bash -e (assertion at line 243; the file moved into the sec/ module in 932bdfc3 with its content unchanged).

## Mechanism

.github/workflows/release.yml runs on every completed CI workflow run whose head_branch starts with v. checks_passed confirms the remote tag resolves to CI's head SHA and exports the tag verbatim as a job output; the only syntax it checks is the v prefix. publish_release then embeds that output with ${{ needs.checks_passed.outputs.tag }} directly inside the run: script of the Compute version from tag step (line 96), and the derived version again unquoted at line 112. GitHub Actions substitutes expressions into the script text before bash parses it, so shell syntax in the tag name is executed. Git accepts $ ( ) { } in ref names (git check-ref-format passes for v$(touch${IFS}release_tag_marker), and the workflow depends on the host delivering the tag unchanged because validate resolves refs/tags/$TAG remotely. publish_release is the only job in the repository with id-token: write and attestations: write (plus a contents: write token); CI, which the tagged commit controls, is capped at contents: read. A principal who can push a v* tag at a commit that passes CI therefore executes arbitrary commands under the release signing identity, which their tagged commit cannot obtain through CI. The workflow is unchanged between 4b98197d and e6b42c33 (git diff is empty for release.yml; ci.yml changed only its toolchain pin and a browser_tests job, not its trigger or permissions), and the committed red test that renders the real step and runs it under the runner's default bash -e is still red.

## Reproduction (fails on current master)

- Tests: `sec_release_tag_shell_injection::sec_compute_version_step_does_not_execute_tag_content`, `sec_release_tag_shell_injection::sec_compute_version_step_still_accepts_a_plain_tag`
- Files: `rust/telepathy-core/tests/core_integration_test/sec/sec_release_tag_shell_injection.rs`
- Command (run from the repository root; the integration crate needs the stable toolchain):

```sh
CARGO_NET_OFFLINE=true cargo +stable nextest run --manifest-path rust/Cargo.toml -p telepathy_core --test core_integration_test --features integration-testing --retries 0 -E 'test(sec_compute_version_step_does_not_execute_tag_content) | test(sec_compute_version_step_still_accepts_a_plain_tag)'
```

- Native interface and input: A principal with push access to v* tags on the repository (the release workflow's own release trigger) who wants to run commands in the release signing job, which their tagged commit cannot reach because CI is contents: read.

- Payload / fixture: `v$(touch${IFS}release_tag_marker)`

Observed result: v52 rerun at 30f18699: FAIL sec::sec_release_tag_shell_injection::sec_compute_version_step_does_not_execute_tag_content at sec_release_tag_shell_injection.rs:243: assertion assert!(!marker.exists()) failed with: tag name reached the release shell as syntax: `v$(touch${IFS}release_tag_marker)` created /tmp/telepathy-sec-release-tag-962749-1797898535228406698/release_tag_marker (bash -e exit=Some(0), version=Some("version="), output=""); the control passed in 0.012 s. Identical to the v17 result at 71059f90.

## Conditions

- Requires push access to v* tags on the repository, the release workflow's own authorization trigger, pointing at a commit that passes CI (for example master HEAD). Whether any role below the intended release operator can push tags is repository-host configuration not present in source.
- The host must deliver the ref bytes unchanged; git's ref-name rules permit $ ( ) { } and the workflow itself depends on verbatim delivery because validate resolves refs/tags/$TAG remotely and requires a match.
- The downstream value of the minted OIDC identity depends on systems outside this repository that trust this repo's GitHub OIDC; none is visible in source, and no secret beyond the contents: write token the tag pusher already holds is reachable from publish_release.

## Suggested fix

Reject any tag that is not a strict release version at the gate, and move every workflow value consumed by a run: script into env: so bash reads it as data. In checks_passed (line 43) replace the v* prefix test with a strict pattern match. In publish_release, pass the tag and the derived version through env: (lines 96 and 112) and re-validate TAG before writing GITHUB_OUTPUT. The committed red test stays green after the change because it extracts the real step whether the expression is in env: or run: and only requires that no marker is created and that v1.2.3 still yields version=1.2.3.

Suggested changes:

- `.github/workflows/release.yml`:

```rust
          # checks_passed / steps.validate: replaces line 43
          [[ "$TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.-]+)?$ ]] || { echo "invalid release tag: $TAG" >&2; exit 1; }

```

- `.github/workflows/release.yml`:

```rust
      - name: Compute version from tag
        id: version
        env:
          TAG: ${{ needs.checks_passed.outputs.tag }}
        run: |
          set -euo pipefail
          [[ "$TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.-]+)?$ ]] || { echo "invalid release tag: $TAG" >&2; exit 1; }
          echo "version=${TAG#v}" >> "$GITHUB_OUTPUT"

```

- `.github/workflows/release.yml`:

```rust
      - name: Rename and package files
        env:
          VER: ${{ steps.version.outputs.version }}
        run: |
          set -eux
          VER="$VER"

```


The audit describes the fix and does not change production code. Once the fix lands, keep this test as the regression test, make it green, add a solution doc under docs/solutions/ and update the status row.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
