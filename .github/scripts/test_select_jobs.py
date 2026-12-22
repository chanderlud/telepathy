#!/usr/bin/env python3
"""Checks select_jobs.py against ci.yml, the repository's files and real diffs.

Run with: python3 .github/scripts/test_select_jobs.py
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from fnmatch import fnmatchcase
from pathlib import Path

import yaml

from select_jobs import ALL_JOBS, ALL_TARGETS, FLUTTER_BUILDS, RULES, select_for_paths

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = Path(__file__).with_name("select_jobs.py")
WORKFLOWS = ROOT / ".github" / "workflows"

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
        self.assert_selects(["docs/CLI.md"], {"test_rust"}, set())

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
            ["test/web/loading_screen_test.dart"], {"lint_flutter", "test_flutter"}, set()
        )

        self.assert_selects(["android/build.gradle"], {"build_flutter", "smoke"}, {"apk"})
        self.assert_selects(
            ["web/index.html"], {"test_flutter", "build_flutter", "browser_tests"}, {"web"}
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
    """Fails when the rules no longer describe the workflows or the source."""

    def test_every_ci_job_is_gated_on_its_own_name(self) -> None:
        jobs = yaml.safe_load((WORKFLOWS / "ci.yml").read_text(encoding="utf-8"))["jobs"]
        del jobs["select_jobs"]

        self.assertEqual(set(jobs), ALL_JOBS)
        for name, job in jobs.items():
            with self.subTest(job=name):
                gate = (
                    "!cancelled() && !failure() && "
                    f"contains(fromJSON(needs.select_jobs.outputs.jobs), '{name}')"
                )
                self.assertIn(gate, job["if"])
                self.assertIn("select_jobs", job["needs"])

    def test_every_smoke_job_is_gated_on_a_flutter_target(self) -> None:
        workflow = yaml.safe_load((WORKFLOWS / "smoke.yml").read_text(encoding="utf-8"))
        gate = re.compile(
            r"\$\{\{ contains\(fromJSON\(inputs\.builds\)\.\*\.target, '(\w+)'\) \}\}"
        )
        targets = [gate.fullmatch(job["if"])[1] for job in workflow["jobs"].values()]

        self.assertCountEqual(targets, ALL_TARGETS - {"web"})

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

    def test_files_read_by_rust_code_select_the_rust_tests(self) -> None:
        self.assert_references_select("rust", ".rs", r'"(\.\./[^"\n]+)"', "test_rust")

    def test_files_read_by_flutter_tests_select_the_flutter_tests(self) -> None:
        self.assert_references_select(
            "test", ".dart", r"File\('([^'\n]+)'\)", "test_flutter"
        )

    def assert_references_select(
        self, area: str, suffix: str, reference_pattern: str, job: str
    ) -> None:
        """Checks that files outside area named by its sources select job."""
        files = tracked_files()
        references = {}
        for source in files:
            if not source.startswith(f"{area}/") or not source.endswith(suffix):
                continue
            text = (ROOT / source).read_text(encoding="utf-8")
            # include_str! resolves against the source file. Code that opens a
            # file resolves it against its crate, or the root for Flutter tests.
            crate = Path(*Path(source).parts[:2]) if area == "rust" else Path()
            for reference in re.findall(reference_pattern, text):
                for directory in (Path(source).parent, crate):
                    path = os.path.normpath(directory / reference)
                    if path in files and not path.startswith(f"{area}/"):
                        references[path] = source

        self.assertTrue(references, "The scan found no references, so it checks nothing.")
        for path, source in references.items():
            with self.subTest(path=path, read_by=source):
                self.assertIn(job, select_for_paths([path]).jobs())


if __name__ == "__main__":
    unittest.main()
