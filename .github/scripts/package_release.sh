#!/usr/bin/env bash
# Renames and zips the builds in artifacts/ into dist/ for a GitHub release.
#
# Usage: package_release.sh TAG
set -eux

TAG="${1:?the release tag is required}"
VER="${TAG#v}"

mkdir -p dist
ls -R artifacts

#
# ANDROID
#
mv "artifacts/telepathy_ubuntu-24.04_apk/telepathy.apk" \
   "dist/telepathy-${VER}-android.apk"

#
# WINDOWS (installer + portable zip)
#
mv "artifacts/telepathy_windows-2022_windows/telepathy-windows-x64.exe" \
   "dist/telepathy-${VER}-windows-installer-x86_64.exe"

cd artifacts/telepathy_windows-2022_windows
zip -r "../../dist/telepathy-${VER}-windows-standalone-x86_64.zip" telepathy
cd ../../

mv "artifacts/telepathy_macos-15_macos/telepathy-macos-universal-unsigned.dmg" \
   "dist/telepathy-${VER}-macos-universal-unsigned.dmg"

mv "artifacts/telepathy_macos-15_ios/telepathy-ios-unsigned-app.zip" \
   "dist/telepathy-${VER}-ios-arm64-unsigned-app.zip"

# GitHub artifacts drop executable bits, so the Linux zips need them restored.
chmod +x \
  artifacts/telepathy_ubuntu-24.04_linux/telepathy/telepathy \
  artifacts/telepathy_ubuntu-22.04_linux/telepathy/telepathy \
  artifacts/telepathy_ubuntu22.04_aarch64/telepathy/telepathy \
  artifacts/telepathy_ubuntu24.04_aarch64/telepathy/telepathy

#
# LINUX x86_64 (built on ubuntu-24.04 -> noble)
#
mv "artifacts/telepathy_ubuntu-24.04_linux/telepathy.deb" \
   "dist/telepathy-${VER}-noble-x86_64.deb"

mv "artifacts/telepathy_ubuntu-24.04_linux/telepathy.rpm" \
   "dist/telepathy-${VER}-noble-x86_64.rpm"

cd artifacts/telepathy_ubuntu-24.04_linux
zip -r "../../dist/telepathy-${VER}-noble-x86_64.zip" telepathy
cd ../../

#
# LINUX x86_64 (built on ubuntu-22.04 -> jammy)
#
mv "artifacts/telepathy_ubuntu-22.04_linux/telepathy.deb" \
   "dist/telepathy-${VER}-jammy-x86_64.deb"

mv "artifacts/telepathy_ubuntu-22.04_linux/telepathy.rpm" \
   "dist/telepathy-${VER}-jammy-x86_64.rpm"

cd artifacts/telepathy_ubuntu-22.04_linux
zip -r "../../dist/telepathy-${VER}-jammy-x86_64.zip" telepathy
cd ../../

#
# LINUX aarch64 (built on ubuntu-22.04 -> jammy)
#
mv "artifacts/telepathy_ubuntu22.04_aarch64/telepathy.deb" \
   "dist/telepathy-${VER}-jammy-aarch64.deb"

mv "artifacts/telepathy_ubuntu22.04_aarch64/telepathy.rpm" \
   "dist/telepathy-${VER}-jammy-aarch64.rpm"

cd artifacts/telepathy_ubuntu22.04_aarch64
zip -r "../../dist/telepathy-${VER}-jammy-aarch64.zip" telepathy
cd ../../

#
# LINUX aarch64 (built on ubuntu-24.04 -> noble)
#
mv "artifacts/telepathy_ubuntu24.04_aarch64/telepathy.deb" \
   "dist/telepathy-${VER}-noble-aarch64.deb"

mv "artifacts/telepathy_ubuntu24.04_aarch64/telepathy.rpm" \
   "dist/telepathy-${VER}-noble-aarch64.rpm"

cd artifacts/telepathy_ubuntu24.04_aarch64
zip -r "../../dist/telepathy-${VER}-noble-aarch64.zip" telepathy
cd ../../

#
# WEB bundle
#
cd artifacts/telepathy_ubuntu-24.04_web
zip -r "../../dist/telepathy-${VER}-web.zip" telepathy
cd ../../

echo "Final files:"
ls -lh dist
