#!/usr/bin/env python3
"""Fails when a source file or folder has grown past what one subject needs, or has a name
that does not say what is in it. .agents/rules/code-layout.md says how to split one."""

from __future__ import annotations

import re
import sys
from collections import defaultdict
from pathlib import Path, PurePosixPath

ROOTS = ("rust", "lib", "test", "system-tests", ".github/scripts")
SUFFIXES = {".rs", ".dart", ".py"}
SKIPPED_FOLDERS = {"target", "artifacts", "__pycache__", "build", ".dart_tool"}
GENERATED = re.compile(r"frb_generated|\.(freezed|g)\.dart$|^lib/core/rust/")

MAX_PRODUCTION_LINES = 500
MAX_INLINE_TEST_LINES = 100
MAX_TEST_FILE_LINES = 800
MAX_FOLDER_ENTRIES = 10

VAGUE_NAMES = {"common", "helper", "helpers", "internal", "misc", "util", "utils"}
# Files that a folder has because of the language, and the tests beside a Rust module.
NOT_AN_ENTRY = {"mod.rs", "lib.rs", "main.rs", "tests.rs", "__init__.py", "conftest.py", "index.dart"}
RUST_TEST_FOLDERS = {"tests", "benches", "examples"}

INLINE_TESTS = re.compile(
    r"^#\[cfg\(test\)\]\n(?:#\[[^\n]*\]\n)*(?:pub(?:\([a-z:]+\))? )?mod \w+ \{\n.*?^\}$", re.M | re.S
)


def is_test(path: PurePosixPath) -> bool:
    if path.suffix == ".rs":
        return path.name == "tests.rs" or bool(RUST_TEST_FOLDERS & set(path.parts))
    if path.suffix == ".dart":
        return path.parts[0] == "test"
    return path.name.startswith("test_")


def file_problems(path: PurePosixPath, text: str) -> list[str]:
    lines = len(text.splitlines())
    if is_test(path):
        if lines > MAX_TEST_FILE_LINES:
            return [f"{path}: {lines} lines of tests, over {MAX_TEST_FILE_LINES}"]
        return []
    problems = []
    if path.suffix == ".rs":
        inline = sum(match.group().count("\n") + 1 for match in INLINE_TESTS.finditer(text))
        lines -= inline
        if inline > MAX_INLINE_TEST_LINES:
            problems.append(f"{path}: {inline} lines of inline tests, over {MAX_INLINE_TEST_LINES}")
    if lines > MAX_PRODUCTION_LINES:
        problems.append(f"{path}: {lines} lines, over {MAX_PRODUCTION_LINES}")
    return problems


def layout_problems(files: dict[PurePosixPath, str]) -> list[str]:
    problems = []
    entries = defaultdict(set)
    for path, text in files.items():
        problems += file_problems(path, text)
        if path.name not in NOT_AN_ENTRY:
            entries[path.parent].add(path.name)
        for folder in path.parents:
            if folder.name and folder.name != "tests":
                entries[folder.parent].add(folder.name)
    for folder, names in entries.items():
        if folder == PurePosixPath("."):
            continue
        if len(names) > MAX_FOLDER_ENTRIES:
            problems.append(f"{folder}: {len(names)} files and folders, over {MAX_FOLDER_ENTRIES}")
        for name in names:
            if name.split(".")[0] in VAGUE_NAMES:
                problems.append(f"{folder / name}: the name does not say what is in it")
    return sorted(problems)


def concerns(problem: str, argument: str) -> bool:
    """Whether a problem is in the given file or folder, or in a folder that holds it."""
    wanted, place = PurePosixPath(argument), PurePosixPath(problem.split(": ")[0])
    return place.is_relative_to(wanted) or wanted.is_relative_to(place)


def source_files(root: Path) -> dict[PurePosixPath, str]:
    files = {}
    for top in ROOTS:
        for path in (root / top).rglob("*"):
            relative = PurePosixPath(path.relative_to(root).as_posix())
            if (
                path.suffix in SUFFIXES
                and not SKIPPED_FOLDERS & set(relative.parts)
                and not GENERATED.search(str(relative))
            ):
                files[relative] = path.read_text(encoding="utf-8")
    return files


def main(arguments: list[str], root: Path = Path(__file__).resolve().parents[2]) -> int:
    problems = [
        problem
        for problem in layout_problems(source_files(root))
        if not arguments or any(concerns(problem, argument) for argument in arguments)
    ]
    for problem in problems:
        print(problem)
    if problems:
        print(f"\n{len(problems)} problems. See .agents/rules/code-layout.md.", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
