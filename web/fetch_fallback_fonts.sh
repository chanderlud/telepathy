#!/usr/bin/env bash
# Downloads the fallback fonts that flutter_bootstrap.js points to. Flutter would
# otherwise fetch them from Google, which tells Google who uses Telepathy.
set -euo pipefail
cd "$(dirname "$0")"

# The set that Flutter's web engine was built for. Both values change with it.
version=eafae0f49fbf9af7858049ad666b7223bdd7588162d8a687ec7870eb5952055d
sha256=0c9032d50844b3778f11ab6bf48000f2d64ff48604143136a381582579a6c1c6
url="https://chrome-infra-packages.appspot.com/dl/flutter/flutter_font_fallbacks/+/$version"

if ! command -v flutter >/dev/null; then
  echo "flutter is not on PATH. The fallback fonts must match its web engine." >&2
  exit 1
fi
flutter_root="$(dirname "$(dirname "$(readlink -f "$(command -v flutter)")")")"
if ! grep -q "$version" "$flutter_root/DEPS"; then
  echo "Flutter now uses other fallback fonts. Copy the version of" >&2
  echo "flutter/flutter_font_fallbacks from $flutter_root/DEPS into $0," >&2
  echo "then update its sha256." >&2
  exit 1
fi

if [ "$(cat fallback_fonts/VERSION 2>/dev/null)" = "$version" ]; then
  exit 0
fi

archive="$(mktemp)"
trap 'rm -f "$archive"' EXIT
curl --fail --silent --show-error --location --retry 3 --output "$archive" "$url"
echo "$sha256  $archive" | shasum -a 256 --check --quiet
rm -rf fallback_fonts
unzip -q "$archive" -x 'cipd*' '.cipdpkg/*' -d fallback_fonts
echo "$version" > fallback_fonts/VERSION
