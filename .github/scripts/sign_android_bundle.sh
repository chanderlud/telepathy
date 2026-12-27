#!/usr/bin/env bash
# Signs an app bundle with the Google Play upload key.
set -euo pipefail

BUNDLE="${1:?the app bundle is required}"
: "${ANDROID_UPLOAD_KEYSTORE_BASE64:?the upload keystore is required}"
: "${ANDROID_UPLOAD_KEYSTORE_PASSWORD:?the upload keystore password is required}"
: "${ANDROID_UPLOAD_KEY_ALIAS:?the upload key alias is required}"

keystore="$(mktemp)"
trap 'rm -f "$keystore"' EXIT
base64 --decode <<< "$ANDROID_UPLOAD_KEYSTORE_BASE64" > "$keystore"

# Gradle signs the bundle with a debug key. jarsigner would add a second signature.
zip --quiet --delete "$BUNDLE" 'META-INF/*'
jarsigner -keystore "$keystore" -storepass:env ANDROID_UPLOAD_KEYSTORE_PASSWORD \
  "$BUNDLE" "$ANDROID_UPLOAD_KEY_ALIAS"

# jarsigner exits with 0 for an unsigned file, so check what it prints.
jarsigner -verify "$BUNDLE" | grep --fixed-strings 'jar verified.'
