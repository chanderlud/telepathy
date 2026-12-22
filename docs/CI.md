# CI Job Selection

Pull requests run only the CI jobs their changed files need. The `Select Jobs` job
in [ci.yml](../.github/workflows/ci.yml) runs
[select_jobs.py](../.github/scripts/select_jobs.py), and every other job checks
its output before starting.

| Event | Jobs |
| --- | --- |
| Pull request | The jobs for the files it changes against its base branch |
| Push to `master` | Every job |
| `v*` tag | Every job except the launch checks, which need debug builds |
| Manual run of the `CI` workflow | Every job |

A pull request is compared as a whole on every push, so a cancelled or failed
run never hides an earlier commit. The full run on `master` catches anything the
rules missed and fills the build caches that pull requests read. `Release`
publishes the artifacts of a successful tag run, so tag runs build every
platform.

## What a change runs

`RULES` in `select_jobs.py` is the authority. This is an overview:

| Changed files | Jobs |
| --- | --- |
| Markdown, `docs/`, `.agents/`, `scripts/` | None |
| `docs/CLI.md` | Rust tests, because a `telepathy-cli` test compiles it in |
| `lib/`, `rust_builder/`, fonts, icons | Flutter lint and tests, all app builds, launch checks, browser tests |
| `pubspec.*`, generated bindings | The same, and the bindings check |
| `test/` | Flutter lint and tests |
| `android/`, `ios/`, `linux/`, `macos/`, `windows/` | That platform's build and launch check |
| `web/` | Flutter tests, web build, browser tests |
| Rust tests, benches and examples | Rust lint and tests |
| `rust/telepathy-cli/` | Rust lint, tests and builds, system tests, browser tests |
| `system-tests/scenarios/`, `system-tests/tests/` | System tests |
| `system-tests/browser/` | Browser tests |
| The rest of `system-tests/` | System tests, browser tests |
| Everything else, including `telepathy-core`, `telepathy-audio`, `.github/` and new directories | Every job |

A pull request that touches several rows runs all of their jobs. A moved file
counts under both its old and new path. Browser tests also run the web build
they download.

## Check a selection

Preview the jobs for the commits on a branch:

```sh
git fetch origin
python3 .github/scripts/select_jobs.py "$(git merge-base origin/master HEAD)"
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
`include_str!`. Several rules exist because one area reads another's files:
`telepathy-core` tests open `assets/sounds/`, and Flutter tests read
`web/index.html`.

Run the tests after changing the rules, `ci.yml` or `smoke.yml`. They need
PyYAML, and CI runs them before each selection:

```sh
python3 .github/scripts/test_select_jobs.py
```

They fail when:

- a job in `ci.yml` is missing from `ALL_JOBS` or lacks its condition
- a rule no longer matches any tracked file, for example after a rename
- Rust code or a Flutter test names a file outside its area that does not select
  its tests. The scan finds quoted `../` paths in Rust and `File('...')` in
  Dart. Paths assembled at run time need a rule checked by hand.

### Add a job

1. Add the job to `ci.yml` with `select_jobs` in its `needs` and this condition,
   using the job's own ID:

   ```yaml
   if: ${{ !cancelled() && !failure() && contains(fromJSON(needs.select_jobs.outputs.jobs), 'my_job') }}
   ```

   GitHub skips a job when a job it needs was skipped, unless its condition
   calls a status function. `!cancelled() && !failure()` lets it start after a
   skipped job and still stops it after a failed one.
2. Add its ID to `ALL_JOBS`, and to each rule whose files it checks.
3. If it downloads a build artifact, have `Selection.add` select that build, as it
   does for `browser_tests`.

### Add a Flutter build

Add the image and target to `FLUTTER_BUILDS`, which supplies the matrix in
[build-flutter.yml](../.github/workflows/build-flutter.yml). For a new target,
add a rule for its platform directory and a launch check in
[smoke.yml](../.github/workflows/smoke.yml).
