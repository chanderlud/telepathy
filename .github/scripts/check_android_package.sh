#!/usr/bin/env bash
# Checks that an APK or app bundle supports phones with 16 KB memory pages.
set -euo pipefail

PACKAGE="${1:?the APK or app bundle is required}"
MINIMUM_ALIGNMENT=0x4000

libraries="$(mktemp -d)"
trap 'rm -rf "$libraries"' EXIT

# A bundle keeps its libraries under base/. unzip fails if an ABI has none.
unzip -q "$PACKAGE" '*lib/arm64-v8a/*.so' '*lib/x86_64/*.so' -d "$libraries"

failed=0
while IFS= read -r library; do
  alignments="$(readelf --program-headers --wide "$library" | awk '$1 == "LOAD" { print $NF }')"
  for alignment in ${alignments:-0}; do
    if (( alignment < MINIMUM_ALIGNMENT )); then
      echo "${library#"$libraries"/}: LOAD segment aligned to $alignment, expected at least $MINIMUM_ALIGNMENT" >&2
      failed=1
      break
    fi
  done
done < <(find "$libraries" -name '*.so' | sort)

if [[ "$PACKAGE" == *.apk ]]; then
  build_tools="$(find "$ANDROID_HOME/build-tools" -mindepth 1 -maxdepth 1 | sort --version-sort | tail -n 1)"
  "$build_tools/zipalign" -c -P 16 -v 4 "$PACKAGE" || failed=1
  "$build_tools/apksigner" verify "$PACKAGE" || failed=1
fi

exit "$failed"
