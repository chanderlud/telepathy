#!/usr/bin/env python3
"""Runs package_release.sh on a set of builds.

Run with: python3 .github/scripts/test_package_release.py
"""

from __future__ import annotations

import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPT = Path(__file__).with_name("package_release.sh")

# What the release downloads, by artifact. A trailing slash marks a directory.
LINUX_FILES = ("telepathy.deb", "telepathy.rpm", "telepathy/telepathy")
ARTIFACTS = {
    "telepathy_ubuntu-24.04_apk": ("telepathy.apk",),
    "telepathy_windows-2022_windows": ("telepathy-windows-x64.exe", "telepathy/"),
    "telepathy_macos-15_macos": ("telepathy-macos-universal-unsigned.dmg",),
    "telepathy_macos-15_ios": ("telepathy-ios-unsigned-app.zip",),
    "telepathy_ubuntu-24.04_linux": LINUX_FILES,
    "telepathy_ubuntu-22.04_linux": LINUX_FILES,
    "telepathy_ubuntu22.04_aarch64": LINUX_FILES,
    "telepathy_ubuntu24.04_aarch64": LINUX_FILES,
    "telepathy_ubuntu-24.04_web": ("telepathy/",),
}
RELEASE_SUFFIXES = (
    "android.apk",
    "windows-installer-x86_64.exe",
    "windows-standalone-x86_64.zip",
    "macos-universal-unsigned.dmg",
    "ios-arm64-unsigned-app.zip",
    "noble-x86_64.deb",
    "noble-x86_64.rpm",
    "noble-x86_64.zip",
    "jammy-x86_64.deb",
    "jammy-x86_64.rpm",
    "jammy-x86_64.zip",
    "jammy-aarch64.deb",
    "jammy-aarch64.rpm",
    "jammy-aarch64.zip",
    "noble-aarch64.deb",
    "noble-aarch64.rpm",
    "noble-aarch64.zip",
    "web.zip",
)
LINUX_ZIP_SUFFIXES = (
    "noble-x86_64.zip",
    "jammy-x86_64.zip",
    "jammy-aarch64.zip",
    "noble-aarch64.zip",
)


class PackageReleaseTest(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = Path(directory.name)
        for artifact, names in ARTIFACTS.items():
            for name in names:
                path = self.directory / "artifacts" / artifact / name
                if name.endswith("/"):
                    path /= "build.txt"
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(f"{artifact} {name}", encoding="utf-8")

    def package(self, *arguments: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["bash", str(SCRIPT), *arguments],
            cwd=self.directory,
            capture_output=True,
            text=True,
        )

    def assert_packages(self, tag: str, version: str) -> None:
        result = self.package(tag)

        self.assertEqual(result.returncode, 0, result.stderr)
        dist = self.directory / "dist"
        self.assertCountEqual(
            [path.name for path in dist.iterdir()],
            [f"telepathy-{version}-{suffix}" for suffix in RELEASE_SUFFIXES],
        )
        self.assertEqual(
            (dist / f"telepathy-{version}-android.apk").read_text(encoding="utf-8"),
            "telepathy_ubuntu-24.04_apk telepathy.apk",
        )
        # The two Linux releases and architectures differ only by their folder.
        self.assertEqual(
            (dist / f"telepathy-{version}-jammy-aarch64.deb").read_text(encoding="utf-8"),
            "telepathy_ubuntu22.04_aarch64 telepathy.deb",
        )
        with zipfile.ZipFile(dist / f"telepathy-{version}-web.zip") as web:
            self.assertEqual(
                web.read("telepathy/build.txt"), b"telepathy_ubuntu-24.04_web telepathy/"
            )

    def test_release_tag_names_the_packages(self) -> None:
        self.assert_packages("v2.10.0", "2.10.0")

    def test_prerelease_tag_keeps_its_suffix(self) -> None:
        self.assert_packages("v2.8.0-rc.1", "2.8.0-rc.1")

    def test_linux_zips_mark_the_app_executable(self) -> None:
        # Downloaded artifacts have no executable bits, like the files in setUp.
        result = self.package("v2.10.0")

        self.assertEqual(result.returncode, 0, result.stderr)
        for suffix in LINUX_ZIP_SUFFIXES:
            with self.subTest(suffix):
                path = self.directory / "dist" / f"telepathy-2.10.0-{suffix}"
                with zipfile.ZipFile(path) as package:
                    app = package.getinfo("telepathy/telepathy")
                # A zip keeps the Unix mode in the high 16 bits.
                self.assertEqual((app.external_attr >> 16) & 0o111, 0o111)

    def test_shell_syntax_in_a_tag_is_only_text(self) -> None:
        # Git accepts this tag. It runs a command unquoted, inside double quotes
        # and after closing them.
        tag = 'v1$(touch${IFS}marker)";touch${IFS}marker;"'

        self.assert_packages(tag, tag.removeprefix("v"))

        self.assertEqual(list(self.directory.rglob("marker")), [])

    def test_missing_build_fails(self) -> None:
        (self.directory / "artifacts/telepathy_ubuntu-24.04_apk/telepathy.apk").unlink()

        self.assertNotEqual(self.package("v2.10.0").returncode, 0)

    def test_missing_tag_fails(self) -> None:
        self.assertNotEqual(self.package("").returncode, 0)
        self.assertFalse((self.directory / "dist").exists())


if __name__ == "__main__":
    unittest.main()
