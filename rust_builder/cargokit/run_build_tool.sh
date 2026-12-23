#!/usr/bin/env bash

set -e

BASEDIR=$(dirname "$0")

mkdir -p "$CARGOKIT_TOOL_TEMP_DIR"

cd "$CARGOKIT_TOOL_TEMP_DIR"

# Run a copy of Cargokit's build_tool package from the temp folder. Pub then resolves
# it with the committed pubspec.lock, and the Cargokit folder gets no .dart_tool.

BUILD_TOOL_PKG_DIR="$BASEDIR/build_tool"
# The tool names this script as the linker for Android, and its copy cannot find it.
export CARGOKIT_DIR="$BASEDIR"

if [[ -z $FLUTTER_ROOT ]]; then # not defined
  DART=dart
else
  DART="$FLUTTER_ROOT/bin/cache/dart-sdk/bin/dart"
fi

compile_build_tool() {
  cp -R "$BUILD_TOOL_PKG_DIR/pubspec.yaml" "$BUILD_TOOL_PKG_DIR/pubspec.lock" \
    "$BUILD_TOOL_PKG_DIR/bin" "$BUILD_TOOL_PKG_DIR/lib" . &&
    "$DART" pub get --enforce-lockfile &&
    "$DART" compile kernel bin/build_tool.dart
}

# Create alias for `shasum` if it does not exist and `sha1sum` exists
if ! [ -x "$(command -v shasum)" ] && [ -x "$(command -v sha1sum)" ]; then
  shopt -s expand_aliases
  alias shasum="sha1sum"
fi

# To invalidate the compiled kernel we use the hash of ls -LR of the build_tool
# package directory. This should be good enough, as the build_tool package
# itself is not meant to have any path dependencies.

if [[ "$OSTYPE" == "darwin"* ]]; then
  PACKAGE_HASH=$(ls -lTR "$BUILD_TOOL_PKG_DIR" | shasum)
else
  PACKAGE_HASH=$(ls -lR --full-time "$BUILD_TOOL_PKG_DIR" | shasum)
fi

PACKAGE_HASH_FILE=".package_hash"

if [ -f "$PACKAGE_HASH_FILE" ]; then
    EXISTING_HASH=$(cat "$PACKAGE_HASH_FILE")
    if [ "$PACKAGE_HASH" != "$EXISTING_HASH" ]; then
        rm "$PACKAGE_HASH_FILE"
    fi
fi

# Run pub get if needed.
if [ ! -f "$PACKAGE_HASH_FILE" ]; then
    compile_build_tool
    echo "$PACKAGE_HASH" > "$PACKAGE_HASH_FILE"
fi

set +e

"$DART" bin/build_tool.dill "$@"

exit_code=$?

# 253 means invalid snapshot version.
if [ $exit_code == 253 ]; then
  compile_build_tool && "$DART" bin/build_tool.dill "$@"
  exit_code=$?
fi

exit $exit_code
