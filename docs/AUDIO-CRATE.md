# Releasing the Audio Crate

`telepathy-audio` is published on [crates.io](https://crates.io/crates/telepathy-audio) for
other apps. It has its own version and tags, and its releases are independent of the app's.
Telepathy always builds the copy in this repository.

## Release a version

1. Choose the version. Before 1.0, a breaking change raises the minor version, and anything
   else raises the patch version. This finds breaking changes to the API:

   ```sh
   cargo install cargo-semver-checks --locked
   cargo semver-checks --manifest-path rust/Cargo.toml --package telepathy-audio
   ```

   A new major version of a dependency whose types are in the public API is a breaking
   change too. These are `atomic_float`, `audioadapter-buffers`, `bytes`, `cpal`,
   `nnnoiseless`, `rtrb`, `rubato` and `tokio`. Before 1.0, their minor versions count as
   major ones.
2. In a pull request, set the version in `rust/telepathy-audio/Cargo.toml`, run
   `cargo check --manifest-path rust/Cargo.toml` to update `Cargo.lock`, and describe the
   changes in `rust/telepathy-audio/CHANGELOG.md`.
3. After the merge, wait for CI to pass on `master`. Then tag the merge commit:

   ```sh
   git fetch origin
   git tag telepathy-audio-v<version> origin/master
   git push origin telepathy-audio-v<version>
   ```

[publish-audio-crate.yml](../.github/workflows/publish-audio-crate.yml) checks that the tag
matches the manifest and that its commit is on `master`, then publishes. docs.rs builds the
documentation within minutes, and lists failures under
[builds](https://docs.rs/crate/telepathy-audio/latest/builds).

Do not make a GitHub release for the crate without `--latest=false`. The app looks for
updates in the repository's latest release, and would offer the crate as a new app version.

## Fix a bad release

A published version is permanent. `cargo yank --version <version> telepathy-audio` stops new
projects from choosing it, and existing ones keep working. Then release a fixed version.

## Dependencies

crates.io has no git dependencies. `rust/Cargo.toml` therefore patches `nnnoiseless` with our
fork for the app, while users of the crate get the upstream release. The `Check Audio Crate`
job builds the package without the patch, so it fails when the crate needs something that only
the fork has.

## Settings

The workflow has no secret. crates.io trusts it through these values, under the crate's
Settings and Trusted Publishing:

| Setting | Value |
| --- | --- |
| Repository owner | `chanderlud` |
| Repository name | `telepathy` |
| Workflow filename | `publish-audio-crate.yml` |
| Environment | `crates-io` |

The `crates-io` environment is in the repository's settings on GitHub, and only accepts tags
that match `telepathy-audio-v*`.
