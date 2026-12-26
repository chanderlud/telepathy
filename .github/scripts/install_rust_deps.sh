#!/usr/bin/env bash
# GitHub images provide some tools outside apt. Installing their distro
# packages again can pull in a second CMake and its data on every runner.
set -euo pipefail

packages=("$@")
for tool in clang cmake git pkg-config ninja; do
  if ! command -v "$tool" >/dev/null; then
    packages+=("${tool/ninja/ninja-build}")
  fi
done

if (( ${#packages[@]} )); then
  sudo apt-get update
  sudo apt-get install -y --no-install-recommends "${packages[@]}"
fi
