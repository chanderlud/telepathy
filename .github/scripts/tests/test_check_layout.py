#!/usr/bin/env python3
"""Checks check_layout.py on small trees of source files."""

from __future__ import annotations

import contextlib
import io
import tempfile
import unittest
from pathlib import Path, PurePosixPath

import check_layout
from check_layout import layout_problems, source_files


def lines(count: int) -> str:
    return "x\n" * count


def rust_file(production: int, inline_tests: int, attributes: str = "") -> str:
    body = "    #[test]\n" * (inline_tests - 2)
    return lines(production) + f"#[cfg(test)]\n{attributes}mod tests {{\n{body}}}\n"


def problems(files: dict[str, str]) -> list[str]:
    return layout_problems({PurePosixPath(path): text for path, text in files.items()})


class FileTest(unittest.TestCase):
    def test_production_code_has_a_limit(self) -> None:
        for path in ("rust/core/src/room.rs", "lib/room.dart", "system-tests/harness/room.py"):
            with self.subTest(path):
                self.assertEqual(problems({path: lines(500)}), [])
                [problem] = problems({path: lines(501)})
                self.assertIn(f"{path}: 501 lines", problem)

    def test_inline_tests_do_not_count_as_production_code(self) -> None:
        self.assertEqual(problems({"rust/core/src/room.rs": rust_file(490, 99)}), [])

    def test_inline_tests_have_a_limit_of_their_own(self) -> None:
        for attributes in ("", "#[cfg(not(target_family = \"wasm\"))]\n"):
            with self.subTest(attributes):
                text = rust_file(20, 150, attributes)
                [problem] = problems({"rust/core/src/room.rs": text})
                self.assertIn("lines of inline tests, over 100", problem)

    def test_a_last_line_without_a_newline_counts(self) -> None:
        [problem] = problems({"lib/room.dart": lines(500) + "}"})
        self.assertIn("501 lines", problem)

    def test_test_files_may_be_longer(self) -> None:
        for path in (
            "rust/core/src/room/tests.rs",
            "rust/core/src/room/tests/joining.rs",
            "rust/core/tests/room/joining.rs",
            "rust/audio/benches/codec.rs",
            "test/room_test.dart",
            "system-tests/tests/rooms/test_joining.py",
        ):
            with self.subTest(path):
                self.assertEqual(problems({path: lines(800)}), [])
                [problem] = problems({path: lines(801)})
                self.assertIn(f"{path}: 801 lines of tests", problem)


class FolderTest(unittest.TestCase):
    def test_files_and_folders_both_fill_a_folder(self) -> None:
        full = {f"rust/core/src/engine/part{number}.rs": "" for number in range(9)}
        full["rust/core/src/engine/room/mod.rs"] = ""
        self.assertEqual(problems(full), [])

        [problem] = problems(full | {"rust/core/src/engine/call/mod.rs": ""})
        self.assertEqual(
            problem, "rust/core/src/engine: 11 files and folders, over 10"
        )

    def test_files_that_every_folder_has_do_not_fill_it(self) -> None:
        full = {f"rust/core/src/engine/part{number}.rs": "" for number in range(10)}
        own = {"mod.rs": "", "tests.rs": "", "tests/joining.rs": ""}
        self.assertEqual(
            problems(full | {f"rust/core/src/engine/{name}": text for name, text in own.items()}),
            [],
        )

    def test_names_that_fit_anything_are_refused(self) -> None:
        for path in (
            "rust/core/src/utils.rs",
            "rust/core/src/internal/mod.rs",
            "rust/core/tests/core_test/common.rs",
            "lib/core/helpers/dates.dart",
        ):
            with self.subTest(path):
                [problem] = problems({path: ""})
                self.assertIn("does not say what is in it", problem)
        self.assertEqual(problems({"rust/core/src/miscounted.rs": ""}), [])


class CommandTest(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def write(self, path: str, text: str) -> None:
        (self.root / path).parent.mkdir(parents=True, exist_ok=True)
        (self.root / path).write_text(text, encoding="utf-8")

    def run_check(self, *arguments: str) -> tuple[int, str]:
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(io.StringIO()):
            status = check_layout.main([*arguments], self.root)
        return status, output.getvalue()

    def test_generated_files_and_build_output_are_left_out(self) -> None:
        for path in (
            "lib/core/rust/engine.dart",
            "lib/state/room.freezed.dart",
            "rust/core/src/frb_generated.rs",
            "rust/target/debug/build/out.rs",
            "docs/utils.py",
        ):
            self.write(path, lines(2000))
        self.assertEqual(source_files(self.root), {})
        self.assertEqual(self.run_check(), (0, ""))

    def test_a_problem_fails_the_check(self) -> None:
        self.write("lib/room.dart", lines(501))
        self.write("test/zoë_test.dart", "// Ærø 🎧\n" * 801)
        status, output = self.run_check()
        self.assertEqual(status, 1)
        self.assertEqual(len(output.splitlines()), 2)

    def test_a_path_limits_the_check(self) -> None:
        self.write("lib/room.dart", lines(501))
        self.write("test/room_test.dart", lines(801))
        self.assertEqual(self.run_check("rust"), (0, ""))
        status, output = self.run_check("rust", "test/")
        self.assertEqual(status, 1)
        self.assertEqual(output, "test/room_test.dart: 801 lines of tests, over 800\n")

    def test_a_file_is_checked_with_the_folder_that_holds_it(self) -> None:
        for number in range(11):
            self.write(f"lib/rooms/room{number}.dart", "")
            self.write(f"lib/calls/call{number}.dart", "")
        full = "lib/rooms: 11 files and folders, over 10\n"
        self.assertEqual(self.run_check("lib/rooms/room3.dart"), (1, full))
        self.assertEqual(self.run_check("lib/room"), (0, ""))


if __name__ == "__main__":
    unittest.main()
