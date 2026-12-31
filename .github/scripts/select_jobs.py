#!/usr/bin/env python3
"""Selects the CI jobs a change needs, or every job when no branch is given.

docs/CI.md explains the rules. ci.yml reads the "jobs" and "flutter_builds" outputs.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import urllib.request
from collections.abc import Iterable
from dataclasses import dataclass, field
from fnmatch import fnmatchcase

# Selection categories. Each can enable several jobs in CI.
ALL_JOBS = frozenset(
    {
        "lint_rust",
        "lint_flutter",
        "check_audio_crate",
        "check_frb_bindings",
        "test_flutter",
        "test_rust",
        "build_rust",
        "system_tests",
        "build_flutter",
        "build_linux_arm64",
        "browser_tests",
        "smoke",
    }
)

# Pull requests below the top of a stack carry this label. The top one runs the
# checks for the whole stack.
SKIP_LABEL = "skip ci"

# The Flutter build matrix in ci.yml. The image and target name the uploaded artifact,
# telepathy_<image>_<target>, which smoke.yml, browser-tests.yml and release.yml
# download.
FLUTTER_BUILDS = (
    {"image": "windows-2022", "target": "windows"},
    {"image": "macos-15", "target": "macos"},
    {"image": "ubuntu-24.04", "target": "linux"},
    {"image": "ubuntu-22.04", "target": "linux"},
    {"image": "ubuntu-24.04", "target": "apk"},
    {"image": "macos-15", "target": "ios"},
    {"image": "ubuntu-24.04", "target": "web"},
)
ALL_TARGETS = frozenset(build["target"] for build in FLUTTER_BUILDS)


@dataclass(frozen=True)
class Rule:
    """The checks for paths matching any pattern, in which "*" also matches "/".

    Rules leave out the jobs and the web build that Selection.add derives.
    """

    patterns: tuple[str, ...]
    jobs: frozenset[str] = frozenset()
    flutter_targets: frozenset[str] = frozenset()


FLUTTER_APP_JOBS = frozenset({"lint_flutter", "test_flutter", "browser_tests"})

# The first matching rule decides, so specific paths come before general ones.
# A path that no narrower rule covers reaches the last rule and runs everything.
RULES = (
    # The crate's documentation includes its README, and runs the examples in it.
    Rule(("rust/telepathy-audio/README.md",), jobs=frozenset({"check_audio_crate"})),
    # Nothing in CI reads these.
    Rule(("*.md", "docs/*", ".agents/*", "LICENSE", "scripts/*")),
    # Rust tests, benches and examples are not part of any shipped build.
    Rule(
        (
            "rust/.config/nextest.toml",
            "rust/telepathy-audio/benches/*",
            "rust/telepathy-audio/examples/*",
            "rust/telepathy-audio/tests/*",
            "rust/telepathy-cli/tests/*",
            "rust/telepathy-core/tests/*",
        ),
        jobs=frozenset({"lint_rust", "test_rust"}),
    ),
    # The app does not link the CLI. The system and browser tests drive it.
    Rule(
        ("rust/telepathy-cli/*",),
        jobs=frozenset(
            {"lint_rust", "test_rust", "build_rust", "system_tests", "browser_tests"}
        ),
    ),
    # Inputs and output of the Flutter Rust Bridge code generator.
    Rule(
        ("flutter_rust_bridge.yaml", "lib/core/rust/*", "pubspec.lock", "pubspec.yaml"),
        jobs=FLUTTER_APP_JOBS | {"check_frb_bindings", "build_linux_arm64"},
        flutter_targets=ALL_TARGETS,
    ),
    Rule(
        ("rust_builder/*",),
        jobs=FLUTTER_APP_JOBS | {"build_linux_arm64"},
        flutter_targets=ALL_TARGETS,
    ),
    # Rust reads the other assets, so those run everything.
    Rule(
        ("assets/fonts/*", "assets/icons/*", "lib/*"),
        jobs=FLUTTER_APP_JOBS,
        flutter_targets=ALL_TARGETS,
    ),
    Rule(
        ("analysis_options.yaml", "test/*"),
        jobs=frozenset({"lint_flutter", "test_flutter"}),
    ),
    Rule(("android/*",), flutter_targets=frozenset({"apk"})),
    Rule(("ios/*",), flutter_targets=frozenset({"ios"})),
    Rule(
        ("linux/*",),
        jobs=frozenset({"build_linux_arm64"}),
        flutter_targets=frozenset({"linux"}),
    ),
    Rule(("macos/*",), flutter_targets=frozenset({"macos"})),
    Rule(("windows/*",), flutter_targets=frozenset({"windows"})),
    Rule(("web/*",), jobs=frozenset({"browser_tests"})),
    Rule(("system-tests/browser/*",), jobs=frozenset({"browser_tests"})),
    Rule(
        ("system-tests/scenarios/*", "system-tests/tests/*"),
        jobs=frozenset({"system_tests"}),
    ),
    # The browser tests share the harness, Compose services and CLI build.
    Rule(("system-tests/*",), jobs=frozenset({"system_tests", "browser_tests"})),
    Rule(("*",), jobs=ALL_JOBS, flutter_targets=ALL_TARGETS),
)


@dataclass
class Selection:
    """The selected jobs, each with the reason it runs, and Flutter targets."""

    reasons: dict[str, str] = field(default_factory=dict)
    flutter_targets: set[str] = field(default_factory=set)

    def add(self, rule: Rule, reason: str) -> None:
        jobs = set(rule.jobs)
        targets = set(rule.flutter_targets)
        if "browser_tests" in jobs:
            targets.add("web")
        if targets:
            jobs.add("build_flutter")
        # build-flutter.yml launches the web build itself.
        if targets - {"web"}:
            jobs.add("smoke")

        for job in jobs:
            self.reasons.setdefault(job, reason)
        self.flutter_targets |= targets

    def jobs(self) -> list[str]:
        return sorted(self.reasons)

    def flutter_builds(self) -> list[dict[str, str]]:
        return [
            build
            for build in FLUTTER_BUILDS
            if build["target"] in self.flutter_targets
        ]

    def summary(self) -> str:
        lines = ["## Selected CI jobs", "", "| Job | Runs because of |", "| --- | --- |"]
        for job in sorted(ALL_JOBS):
            # A reason is a file name from the pull request. It stays inside its cell,
            # because the runner reads a printed line that starts with "::" as a command.
            reason = " ".join(self.reasons.get(job, "_skipped_").splitlines())
            reason = reason.replace("|", "\\|")
            lines.append(f"| {job} | {reason} |")
        targets = ", ".join(sorted(self.flutter_targets)) or "none"
        lines += ["", f"Flutter targets: {targets}"]
        return "\n".join(lines) + "\n"


def rule_for(path: str) -> Rule:
    return next(
        rule
        for rule in RULES
        if any(fnmatchcase(path, pattern) for pattern in rule.patterns)
    )


def select_for_paths(paths: Iterable[str]) -> Selection:
    selection = Selection()
    for path in paths:
        selection.add(rule_for(path), path)
    return selection


def select_everything() -> Selection:
    selection = Selection()
    selection.add(RULES[-1], "full run")
    return selection


def changed_files(branch: str) -> list[str]:
    # Three dots leave out later commits on the branch. --no-renames also lists a
    # moved file under its old path, so the area it left is still checked.
    diff = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", "-z", f"{branch}...HEAD"],
        check=True,
        stdout=subprocess.PIPE,
        text=True,
    )
    return [path for path in diff.stdout.split("\0") if path]


def pull_request_labels(number: str) -> list[str]:
    """Reads the current labels from the GitHub API.

    The event payload misses later labels, and a re-run replays the first payload.
    """
    api = os.environ["GITHUB_API_URL"]
    repository = os.environ["GITHUB_REPOSITORY"]
    request = urllib.request.Request(
        f"{api}/repos/{repository}/issues/{number}/labels?per_page=100",
        headers={"Authorization": f"Bearer {os.environ['GITHUB_TOKEN']}"},
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        return [label["name"] for label in json.load(response)]


def append_to(environment_variable: str, text: str) -> None:
    path = os.environ.get(environment_variable)
    if path:
        with open(path, "a", encoding="utf-8") as handle:
            handle.write(text)


def main() -> None:
    parser = argparse.ArgumentParser(description="Select the CI jobs a change needs.")
    parser.add_argument("branch", nargs="?", help="branch to compare HEAD with")
    parser.add_argument("--pull-request", help="number of the pull request to check")
    arguments = parser.parse_args()

    number = arguments.pull_request
    skipped = number is not None and SKIP_LABEL in pull_request_labels(number)
    if skipped:
        selection = Selection()
    elif arguments.branch:
        selection = select_for_paths(changed_files(arguments.branch))
    else:
        selection = select_everything()

    summary = selection.summary()
    if skipped:
        summary += f'\nThe pull request is labelled "{SKIP_LABEL}".\n'
    print(summary)
    append_to("GITHUB_STEP_SUMMARY", summary)
    append_to(
        "GITHUB_OUTPUT",
        f"jobs={json.dumps(selection.jobs())}\n"
        f"flutter_builds={json.dumps(selection.flutter_builds())}\n",
    )


if __name__ == "__main__":
    main()
