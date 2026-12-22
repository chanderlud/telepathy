#!/usr/bin/env python3
"""Checks select_jobs.py against the repository's file names and real diffs.

Run with: python3 .github/scripts/test_select_jobs.py
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from fnmatch import fnmatchcase
from pathlib import Path

from select_jobs import ALL_JOBS, ALL_TARGETS, FLUTTER_BUILDS, RULES, select_for_paths

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = Path(__file__).with_name("select_jobs.py")

APP_JOBS = {"lint_flutter", "test_flutter", "build_flutter", "browser_tests", "smoke"}
CLI_JOBS = {
    "lint_rust",
    "test_rust",
    "build_rust",
    "system_tests",
    "build_flutter",
    "browser_tests",
}


def git(directory: Path, *arguments: str) -> str:
    return subprocess.run(
        ["git", *arguments], cwd=directory, check=True, capture_output=True, text=True
    ).stdout


def tracked_files() -> list[str]:
    return git(ROOT, "ls-files", "-z").split("\0")[:-1]


class SelectionTest(unittest.TestCase):
    def assert_selects(self, paths: list[str], jobs: set[str], targets: set[str]) -> None:
        with self.subTest(paths=paths):
            selection = select_for_paths(paths)
            self.assertEqual(set(selection.jobs()), jobs)
            self.assertEqual(selection.flutter_targets, targets)

    def test_each_area_selects_its_checks(self) -> None:
        self.assert_selects([], set(), set())
        self.assert_selects(
            ["README.md", "docs/plans/plan.md", ".agents/skills/system-tests/SKILL.md"],
            set(),
            set(),
        )
        self.assert_selects(["rust/telepathy-audio/README.md"], set(), set())
        self.assert_selects(["docs/CLI.md"], set(), set())

        self.assert_selects(["lib/main.dart"], APP_JOBS, set(ALL_TARGETS))
        self.assert_selects(
            ["pubspec.lock"], APP_JOBS | {"check_frb_bindings"}, set(ALL_TARGETS)
        )
        self.assert_selects(
            ["lib/core/rust/types.dart"],
            APP_JOBS | {"check_frb_bindings"},
            set(ALL_TARGETS),
        )
        self.assert_selects(
            ["test/screens/settings/view_test.dart"],
            {"lint_flutter", "test_flutter"},
            set(),
        )

        self.assert_selects(["android/build.gradle"], {"build_flutter", "smoke"}, {"apk"})
        self.assert_selects(
            ["web/index.html"], {"build_flutter", "browser_tests"}, {"web"}
        )

        self.assert_selects(
            ["rust/telepathy-core/tests/core_integration_test/chat.rs"],
            {"lint_rust", "test_rust"},
            set(),
        )
        self.assert_selects(["rust/telepathy-cli/src/main.rs"], CLI_JOBS, {"web"})

        self.assert_selects(
            ["system-tests/scenarios/smoke_ready.yaml"], {"system_tests"}, set()
        )
        self.assert_selects(
            ["system-tests/browser/web_app.py"], {"build_flutter", "browser_tests"}, {"web"}
        )
        self.assert_selects(
            ["system-tests/harness/process.py"],
            {"system_tests", "build_flutter", "browser_tests"},
            {"web"},
        )

    def test_shared_and_unknown_paths_run_everything(self) -> None:
        for path in (
            "rust/telepathy-core/src/lib.rs",
            "rust/telepathy-core/src/internal/tests/new.rs",
            "rust/telepathy-audio/src/lib.rs",
            "rust/telepathy-new-crate/src/lib.rs",
            "rust/Cargo.lock",
            "assets/sounds/mute.sea",
            "assets/Inconsolata.ttf",
            ".github/workflows/ci.yml",
            ".github/scripts/select_jobs.py",
            "a_new_top_level_file",
        ):
            self.assert_selects([path], set(ALL_JOBS), set(ALL_TARGETS))

    def test_mixed_changes_select_the_union(self) -> None:
        self.assert_selects(
            ["README.md", "android/build.gradle", "rust/telepathy-cli/tests/new.rs"],
            {"build_flutter", "smoke", "lint_rust", "test_rust"},
            {"apk"},
        )
        self.assert_selects(
            ["docs/SYSTEM-TESTS.md", "rust/telepathy-core/src/lib.rs"],
            set(ALL_JOBS),
            set(ALL_TARGETS),
        )

    def test_a_target_selects_every_image_that_builds_it(self) -> None:
        self.assertEqual(
            select_for_paths(["linux/CMakeLists.txt"]).flutter_builds(),
            [
                {"image": "ubuntu-24.04", "target": "linux"},
                {"image": "ubuntu-22.04", "target": "linux"},
            ],
        )


class CommandTest(unittest.TestCase):
    """Runs the command as ci.yml does, on a merge commit in a real repository."""

    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.repository = Path(directory.name) / "repository"
        self.repository.mkdir()
        self.output = Path(directory.name) / "output"

        self.git("init", "--initial-branch=master")
        self.git("config", "user.name", "Ada Lovelace")
        self.git("config", "user.email", "ada@example.com")
        self.git("config", "commit.gpgsign", "false")
        self.commit_file("lib/greeting.dart", "const greeting = 'Hello';\n" * 20)

    def git(self, *arguments: str) -> str:
        return git(self.repository, *arguments)

    def commit_file(self, name: str, content: str) -> None:
        path = self.repository / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
        self.git("add", "--all")
        self.git("commit", "-m", f"Add {name}")

    def merge_pull_request(self) -> None:
        """Merges the topic branch into a master that moved on in the meantime."""
        self.git("switch", "master")
        self.commit_file("rust/telepathy-core/src/lib.rs", "// Unrelated change.\n")
        self.git("merge", "--no-ff", "-m", "Merge pull request", "topic")

    def run_command(self, *arguments: str) -> subprocess.CompletedProcess[str]:
        self.output.write_text("", encoding="utf-8")
        environment = os.environ | {"GITHUB_OUTPUT": str(self.output)}
        environment.pop("GITHUB_STEP_SUMMARY", None)
        return subprocess.run(
            [sys.executable, str(SCRIPT), *arguments],
            cwd=self.repository,
            env=environment,
            capture_output=True,
            text=True,
        )

    def outputs(self) -> dict[str, list]:
        lines = self.output.read_text(encoding="utf-8").splitlines()
        return {
            name: json.loads(value)
            for name, value in (line.split("=", 1) for line in lines)
        }

    def test_pull_request_sees_only_its_own_changes(self) -> None:
        self.git("switch", "-c", "topic")
        self.commit_file("docs/überblick.md", "# Überblick\n")
        self.merge_pull_request()

        result = self.run_command("HEAD^1")

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.outputs(), {"jobs": [], "flutter_builds": []})

    def test_moved_file_still_checks_the_area_it_left(self) -> None:
        self.git("switch", "-c", "topic")
        (self.repository / "docs").mkdir()
        self.git("mv", "lib/greeting.dart", "docs/greeting.dart")
        self.git("commit", "-m", "Move the greeting")
        self.merge_pull_request()

        result = self.run_command("HEAD^1")

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(set(self.outputs()["jobs"]), APP_JOBS)

    def test_no_base_selects_everything(self) -> None:
        result = self.run_command()

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(set(self.outputs()["jobs"]), ALL_JOBS)
        self.assertEqual(self.outputs()["flutter_builds"], list(FLUTTER_BUILDS))

    def test_unknown_base_fails_without_a_selection(self) -> None:
        result = self.run_command("missing-commit")

        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.outputs(), {})


class RepositoryTest(unittest.TestCase):
    """Fails when a rule no longer matches any file in the repository."""

    def test_every_pattern_decides_a_tracked_file(self) -> None:
        files = tracked_files()
        for index, rule in enumerate(RULES):
            earlier = [pattern for other in RULES[:index] for pattern in other.patterns]
            for pattern in rule.patterns:
                with self.subTest(pattern=pattern):
                    self.assertTrue(
                        any(
                            fnmatchcase(path, pattern)
                            and not any(fnmatchcase(path, other) for other in earlier)
                            for path in files
                        ),
                        "The rule is stale: no tracked file reaches it.",
                    )


if __name__ == "__main__":
    unittest.main()
