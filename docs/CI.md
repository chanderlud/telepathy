# CI Job Selection

Pull requests run only the CI jobs their changed files need. The `Select Jobs` job
in [ci.yml](../.github/workflows/ci.yml) runs
[select_jobs.py](../.github/scripts/select_jobs.py), and every other job checks
its output before starting. The same job checks the size of files and folders with
[check_layout.py](../.github/scripts/check_layout.py), as described in
[the code layout rule](../.agents/rules/code-layout.md).

| Event | Jobs |
| --- | --- |
| Pull request | The jobs for the files it changes since it left `master` |
| Pull request labelled `skip ci` | None |
| Push to `master` | Every job |
| `v*` tag | Every job except the launch checks, which need debug builds |
| `telepathy-audio-v*` tag | None. It [publishes the audio crate](AUDIO-CRATE.md) |
| Manual run of the `CI` workflow | Every job |

A pull request is compared as a whole on every push, so a cancelled or failed
run never hides an earlier commit. The full run on `master` catches anything the
rules missed and fills the build caches that pull requests read. `Release`
publishes the artifacts of a successful tag run, so tag runs build every
platform, including both ARM64 Linux packages. Release validates the tag and
commit before downloading the build artifacts from that CI run. Tag artifacts
use repository retention. Other app builds expire after seven days.

After publishing, `Release` deploys the web app and pushes the new version to
the [website](https://github.com/chanderlud/telepathy-nexus), which Cloudflare
then deploys. The website job uses the `WEBSITE_DEPLOY_KEY` secret, a deploy key
with write access to that repository only.

`Sync legal documents` uses the same key. When [PRIVACY.md](../PRIVACY.md) or
[TERMS.md](TERMS.md) changes on `master`, it copies both to the website, so a
merged change is published within minutes, before the next release. Edit them
here, because the next sync overwrites changes made in the website's repository.

## Android releases

A tag run builds an APK for GitHub Releases and an app bundle for Google Play.
[check_android_package.sh](../.github/scripts/check_android_package.sh) fails the
build if either has a 64-bit library that does not support 16 KB memory pages.
Pull requests run the same check on their debug APK.

`Release` signs the bundle with the upload key and keeps it as the
`telepathy-android-app-bundle` artifact of its run. Download it from there and
upload it in Play Console. The signing job reads three secrets from the
`google-play` environment and fails without them. The GitHub release does not
wait for it.

| Secret | Value |
| --- | --- |
| `ANDROID_UPLOAD_KEYSTORE_BASE64` | The upload keystore, encoded with `base64 -w0` |
| `ANDROID_UPLOAD_KEYSTORE_PASSWORD` | The password of the keystore and its key |
| `ANDROID_UPLOAD_KEY_ALIAS` | The alias of the upload key in the keystore |

Android and iOS builds use the number of their CI run as the build number, which
Google Play and the App Store require to rise with every upload. Running a CI run
again keeps its number, so push a new tag to replace a build that was already
uploaded.

## Build caches

Only master saves the Gradle downloads and the six native Rust build caches.
Pull requests can restore those archives. A changed lockfile can mean a cold
build until the next full run on master.

## Stacked pull requests

Add the `skip ci` label to every pull request below the top of a stack. The
top one is compared with `master` rather than its base branch, so it runs the
checks for the whole stack.

Removing the label starts the checks, for example once the pull request below
has merged. Removing any other label leaves the current run alone. Adding
`skip ci` does not stop a run that has started. If the labels cannot be read,
`Select Jobs` fails and nothing runs.

## Web previews

Add the `preview` label to a pull request to try its web app without building
it. [web-preview.yml](../.github/workflows/web-preview.yml) makes a release
build, deploys it to Cloudflare Pages and comments with the link. Each push
updates the same address and comment until the label is removed.

The `skip ci` label does not affect previews, so any pull request in a stack can
have one. Pull requests from forks get none, because they cannot read the
Cloudflare secrets.

Previews are public and use the real relays. Each address has its own browser
storage, so a preview starts without your profile. Cloudflare deletes old
deployments under its [retention limits](https://developers.cloudflare.com/pages/platform/limits/#deployments).

## What a change runs

`RULES` in `select_jobs.py` is the authority. This is an overview:

| Changed files | Jobs |
| --- | --- |
| Markdown, `docs/`, `.agents/`, `scripts/` | None |
| `rust/telepathy-audio/README.md` | Audio crate check, because the crate's documentation includes it |
| `lib/`, fonts, icons | Flutter lint and tests, all app builds, launch checks, browser tests |
| `rust_builder/` | The same, and the Linux ARM64 build |
| `pubspec.*`, generated bindings | The same, and the bindings check |
| `test/` | Flutter lint and tests |
| `android/`, `ios/`, `linux/`, `macos/`, `windows/` | That platform's build and launch check. `linux/` includes the ARM64 build |
| `web/` | Web build, browser tests |
| Rust tests, benches and examples | Rust lint and tests |
| `rust/telepathy-cli/` | Rust lint, tests and builds, system tests, browser tests |
| `system-tests/scenarios/`, `system-tests/tests/` | System tests |
| `system-tests/browser/` | Browser tests |
| The rest of `system-tests/` | System tests, browser tests |
| Everything else, including `telepathy-core`, `telepathy-audio`, `.github/` and new directories | Every job |

A pull request that touches several rows runs all of their jobs. A moved file
counts under both its old and new path. Browser tests also run the web build
they download.

## Rust checks

Rust builds and tests start after lint. The two test jobs each run the full
core integration suite five times, for ten iterations in total. Group one
also runs the ordinary suite. The Test Rust job combines both JUnit reports
and fails if either group fails. The system tests keep three seeded sweeps
in CI and ten nightly.

## Before pushing bridge changes

After changing a public Rust API, [regenerate the bindings](../.agents/skills/frb-bindings/SKILL.md)
with the pinned toolchain and commit the results. Check the diff locally before
pushing. The bindings job runs alongside the builds, so stale files can fail
CI after other runners have already started.

## Check a selection

Preview the jobs for the commits on a branch:

```sh
git fetch origin
python3 .github/scripts/select_jobs.py origin/master
```

In CI, the summary page of the run lists each job with the first file that
selected it.

Run every job on a branch, for example to check a risky change before merging:

```sh
gh workflow run ci.yml --ref <branch>
```

## Change the rules

The first matching rule decides, so put specific paths above general ones. In
patterns, `*` also matches `/`.

A path without a rule of its own runs every job. Add a rule only after checking
that nothing else reads the path, including tests, build scripts and
`include_str!`. One area can read another's files: `telepathy-core` tests open
`assets/sounds/`, so those assets run every job.

Run the tests of the CI scripts after changing the rules. CI runs them before each
selection:

```sh
python3 -m unittest discover -t .github/scripts -s .github/scripts/tests
```

They run the selector on sample paths and real merges, and fail when a rule no
longer matches any tracked file, for example after a rename. They do not read
the workflows, so check a new job's condition against the steps below.

### Use a third-party action

Pin actions from outside `actions/` to a full commit, with the version as a
comment. A tag can be moved to other code. Dependabot proposes updates each week,
and `test_action_pins.py`, which CI runs beside the selection tests, rejects a tag.

### Add a job

1. Add the job to `ci.yml` with `select_jobs` in its `needs` and this condition,
   using the job's own ID:

   ```yaml
   if: ${{ !cancelled() && !failure() && contains(fromJSON(needs.select_jobs.outputs.jobs || '[]'), 'my_job') }}
   ```

   GitHub skips a job when a job it needs was skipped, unless its condition
   calls a status function. `!cancelled() && !failure()` lets it start after a
   skipped job and still stops it after a failed one.
2. Add its ID to `ALL_JOBS`, and to each rule whose files it checks.
3. If it downloads a build artifact, have `Selection.add` select that build, as it
   does for `browser_tests`.

### Add a Flutter build

Add the image and target to `FLUTTER_BUILDS`, which supplies the matrix in
[ci.yml](../.github/workflows/ci.yml). Each matrix entry calls
[build-flutter.yml](../.github/workflows/build-flutter.yml) for one build
and its consumers. Browser tests follow web. Desktop and Android launch
checks follow their own builds. Only Ubuntu 24.04 launches the Linux app.
The iOS simulator builds from source alongside the device build.

For a new target, add a rule for its platform directory and a launch check in
[smoke.yml](../.github/workflows/smoke.yml). Keep cancellation on the parent CI
workflow so concurrent launches on the same ref can finish independently.
