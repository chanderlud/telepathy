---
name: frb-bindings
description: Regenerate and commit the Flutter Rust Bridge bindings. Use after changing a public telepathy-core member or its doc comment, or bumping flutter_rust_bridge.
---

# FRB Bindings

CI regenerates the bindings and fails on any difference. They include the doc comments of public members. The output depends on the codegen version and the Rust toolchain, so match both to CI. Never edit the generated files by hand.

The generator writes one Dart file for each Rust module that defines a public item, so moving an item changes the Dart import. The app imports the types through `lib/core/types.dart`: export the file of a new module under `types` there.

## Regenerate

```sh
export RUSTUP_TOOLCHAIN="$(sed -n "s/^  RUSTUP_TOOLCHAIN: '\(.*\)'/\1/p" .github/workflows/ci.yml)"
sed -n 's/^  flutter_rust_bridge: //p' pubspec.yaml   # must equal the next line
flutter_rust_bridge_codegen --version
flutter_rust_bridge_codegen generate
cargo fmt --manifest-path rust/Cargo.toml --all
```

`cargo fmt` is required because raw codegen output is not formatted the way CI expects.

Commit every generated change this lists:

```sh
git status --porcelain -- lib/core/rust rust/telepathy-core/src/frb_generated.rs
```

Codegen builds the crate's dependencies when `cargo-expand` is missing. If that fails in `alsa-sys`, install `libasound2-dev` and `pkg-config`.

## Install the matching codegen

Download the prebuilt binary, because `cargo install` compiles for a long time. On Linux x86_64:

```sh
version="$(sed -n 's/^  flutter_rust_bridge: //p' pubspec.yaml)"
asset="flutter_rust_bridge_codegen-x86_64-unknown-linux-gnu-v${version}.tgz"
base="https://github.com/fzyzcjy/flutter_rust_bridge/releases/download/v${version}"
download="$(mktemp -d)"
curl -sSfL "${base}/${asset}" -o "${download}/${asset}"
echo "$(curl -sSfL "${base}/${asset}.sha256")  ${download}/${asset}" | sha256sum -c -
tar -xzf "${download}/${asset}" -C ~/.cargo/bin
```
