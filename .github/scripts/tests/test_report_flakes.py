#!/usr/bin/env python3
"""Runs report_flakes.py on the reports nextest and the system tests write."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "report_flakes.py"

PANIC = """
thread 'call::offer_protocol::rings_once' (4127) panicked at telepathy-core/tests/call.rs:48:9:
the callee rang twice | 100% of attempts
note: run with RUST_BACKTRACE=1 environment variable to display a backtrace
"""


def testcase(name: str, *attempts: str) -> str:
    """One nextest test case. Each attempt is the tag of a failed attempt."""
    children = "".join(
        f'<{tag} message="exit code 101" type="test failure">{PANIC}</{tag}>' for tag in attempts
    )
    return f'<testcase name="{name}" classname="telepathy_core::core_integration_test">{children}</testcase>'


def junit(*cases: str) -> str:
    return f'<testsuites><testsuite name="core">{"".join(cases)}</testsuite></testsuites>'


def outcome(nodeid: str, result: str, *reasons: str) -> dict:
    return {
        "nodeid": nodeid,
        "outcome": result,
        "failed_attempts": len(reasons),
        "failure_reasons": list(reasons),
    }


class ReportFlakesTest(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = Path(directory.name)
        self.summary = self.directory / "summary.md"

    def write(self, name: str, content: str | bytes) -> Path:
        path = self.directory / name
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(content, bytes):
            path.write_bytes(content)
        else:
            path.write_text(content, encoding="utf-8")
        return path

    def report(self, *arguments: object, summary_file: bool = True) -> subprocess.CompletedProcess[str]:
        environment = dict(os.environ)
        environment.pop("GITHUB_STEP_SUMMARY", None)
        if summary_file:
            environment["GITHUB_STEP_SUMMARY"] = str(self.summary)
        return subprocess.run(
            [sys.executable, str(SCRIPT), *map(str, arguments)],
            env=environment,
            capture_output=True,
            text=True,
        )

    def summary_rows(self) -> list[str]:
        return [line for line in self.summary.read_text(encoding="utf-8").splitlines() if line]

    def test_nextest_flaky_test_is_reported_and_does_not_fail_the_step(self) -> None:
        first = self.write(
            "1/ci.xml",
            junit(
                testcase("call::rings_once", "flakyFailure", "flakyFailure"),
                testcase("room::joins"),
            ),
        )
        second = self.write("2/ci.xml", junit(testcase("call::rings_once"), testcase("room::joins")))

        result = self.report("nextest", first, second)

        self.assertEqual(result.returncode, 0, result.stderr)
        name = "telepathy_core::core_integration_test call::rings_once"
        self.assertEqual(
            self.summary_rows(),
            [
                "### Rust test flakes (nextest)",
                "2 tests, 1 flaky (passed on retry), 0 failed every retry.",
                "| Flaky test | Runs needing a retry | Failed attempts | First failure messages |",
                "|---|---|---|---|",
                # The message is the line after the panic location, with its "|" escaped.
                f"| `{name}` | 1 of 2 | 2 | the callee rang twice \\| 100% of attempts |",
            ],
        )
        self.assertEqual(
            result.stdout.splitlines(),
            [
                f"::warning title=Flaky test::{name} needed a retry in 1 of 2 runs: "
                "the callee rang twice | 100%25 of attempts"
            ],
        )

    def test_nextest_test_that_failed_every_retry_is_listed_as_failed(self) -> None:
        report = self.write(
            "ci.xml",
            junit(
                testcase("call::rings_once", "failure", "rerunFailure", "rerunFailure"),
                testcase("chat::delivers", "flakyError"),
            ),
        )
        # The same test only needed a retry in another run. It still counts as failed.
        stress = self.write("ci-stress.xml", junit(testcase("call::rings_once", "flakyFailure")))

        result = self.report("nextest", report, stress)

        self.assertEqual(result.returncode, 0, result.stderr)
        rows = self.summary_rows()
        self.assertEqual(rows[1], "2 tests, 1 flaky (passed on retry), 1 failed every retry.")
        self.assertEqual(
            rows[4:],
            [
                "| `telepathy_core::core_integration_test chat::delivers` | 1 of 1 | 1 "
                "| the callee rang twice \\| 100% of attempts |",
                "| Failed test | Runs failed | Failure messages |",
                "|---|---|---|",
                "| `telepathy_core::core_integration_test call::rings_once` | 1 of 2 "
                "| the callee rang twice \\| 100% of attempts |",
            ],
        )
        self.assertEqual(len(result.stdout.splitlines()), 1, "only the flaky test is annotated")
        self.assertIn("chat::delivers", result.stdout)

    def test_failure_without_a_panic_uses_its_message_or_first_line(self) -> None:
        report = self.write(
            "ci.xml",
            junit(
                '<testcase name="timeout" classname="core"><flakyFailure message="timed out after 60s">'
                "</flakyFailure></testcase>",
                '<testcase name="signal" classname="core"><flakyFailure>\nSIGSEGV in audio thread\n'
                "more output</flakyFailure></testcase>",
                '<testcase name="silent" classname="core"><flakyError/></testcase>',
            ),
        )

        self.report("nextest", report)

        rows = "\n".join(self.summary_rows())
        self.assertIn("| `core timeout` | 1 of 1 | 1 | timed out after 60s |", rows)
        self.assertIn("| `core signal` | 1 of 1 | 1 | SIGSEGV in audio thread |", rows)
        self.assertIn("| `core silent` | 1 of 1 | 1 | flakyError |", rows)

    def test_missing_nextest_report_is_named(self) -> None:
        report = self.write("1/ci.xml", junit(testcase("room::joins")))
        missing = self.directory / "2" / "ci-stress.xml"

        result = self.report("nextest", report, missing)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"No test report found at `{missing}`.", self.summary_rows())
        self.assertIn("1 tests, 0 flaky (passed on retry), 0 failed every retry.", self.summary_rows())

    def test_missing_reports_are_all_named_and_the_others_still_count(self) -> None:
        first = self.directory / "1" / "ci.xml"
        report = self.write("2/ci.xml", junit(testcase("room::joins")))
        last = self.directory / "3" / "ci-stress.xml"

        result = self.report("nextest", first, report, last)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.summary_rows()[1:],
            [
                f"No test report found at `{first}`, `{last}`.",
                "1 tests, 0 flaky (passed on retry), 0 failed every retry.",
            ],
        )

    def test_errors_and_failed_reruns_count_as_failures_with_their_messages(self) -> None:
        report = self.write(
            "ci.xml",
            junit(
                '<testcase name="binds" classname="net"><error message="address in use"/>'
                '<rerunError message="still in use"/><rerunFailure message="timed out"/></testcase>'
            ),
        )

        self.report("nextest", report)

        self.assertEqual(
            self.summary_rows()[1:],
            [
                "1 tests, 0 flaky (passed on retry), 1 failed every retry.",
                "| Failed test | Runs failed | Failure messages |",
                "|---|---|---|",
                "| `net binds` | 1 of 1 | address in use; still in use; timed out |",
            ],
        )

    def test_panic_message_is_the_line_after_the_panic_when_there_is_one(self) -> None:
        report = self.write(
            "ci.xml",
            junit(
                '<testcase name="cut_off" classname="core"><flakyFailure message="exit code 101">'
                "thread 'a' panicked at src/a.rs:1:1:</flakyFailure></testcase>",
                '<testcase name="last_line" classname="core"><flakyFailure message="exit code 101">'
                "thread 'b' panicked at src/b.rs:2:2:\nthe relay never answered</flakyFailure></testcase>",
            ),
        )

        result = self.report("nextest", report)

        rows = "\n".join(self.summary_rows())
        self.assertIn("| `core cut_off` | 1 of 1 | 1 | exit code 101 |", rows, result.stdout)
        self.assertIn("| `core last_line` | 1 of 1 | 1 | the relay never answered |", rows)

    def test_names_and_messages_stay_inside_their_cell_and_their_table(self) -> None:
        self.write(
            "run/test-outcomes.json",
            json.dumps(
                {
                    "tests": [
                        outcome(
                            "tests/a.py::test_`quoted`[iter-0]",
                            "flaky",
                            "no Connected\nin 20s",
                            "second | reason",
                        ),
                        outcome("tests/b.py::test_fails[iter-0]", "failed", "boom"),
                    ]
                }
            ),
        )

        result = self.report("system-tests", self.directory)

        summary = self.summary.read_text(encoding="utf-8")
        self.assertIn(
            "| `tests/a.py::test_'quoted'` | 1 of 1 | 2 | no Connected in 20s; second \\| reason |\n"
            # Without the empty line the next table would be rows of this one.
            "\n| Failed test | Runs failed | Failure messages |\n",
            summary,
        )
        self.assertEqual(
            result.stdout.splitlines(),
            [
                "::warning title=Flaky test::tests/a.py::test_`quoted` needed a retry in 1 of 1 "
                "runs: no Connected%0Ain 20s; second | reason"
            ],
        )

    def test_report_without_flaky_tests_has_no_table_for_them(self) -> None:
        self.write(
            "run/test-outcomes.json",
            json.dumps({"tests": [outcome("tests/b.py::test_fails[iter-0]", "failed", "boom")]}),
        )

        self.report("system-tests", self.directory)

        self.assertEqual(
            self.summary_rows()[1:],
            [
                "1 tests, 0 flaky (passed on retry), 1 failed every retry.",
                "| Failed test | Runs failed | Failure messages |",
                "|---|---|---|",
                "| `tests/b.py::test_fails` | 1 of 1 | boom |",
            ],
        )

    def test_system_test_iterations_count_as_runs_of_one_test(self) -> None:
        scenario = "tests/calls/test_simultaneous_dials.py::test_call_simultaneous_dial"
        self.write(
            "sweep-0/run-a1/test-outcomes.json",
            json.dumps(
                {
                    "order_seed": "81-0",
                    "tests": [
                        outcome(f"{scenario}[iter-0-clean]", "passed"),
                        outcome(f"{scenario}[iter-1-clean]", "flaky", "call: no Connected in 20s"),
                        outcome(f"{scenario}[iter-0-wan]", "passed"),
                        outcome("tests/test_discovery.py::test_readiness[iter-0]", "passed"),
                        outcome("tests/test_cli_process.py::test_exit[iter-12]", "failed", "a", "b", "c"),
                    ],
                }
            ),
        )
        self.write(
            "sweep-1/run-b2/test-outcomes.json",
            json.dumps(
                {
                    "tests": [
                        outcome(f"{scenario}[iter-0-clean]", "flaky", "setup: EAGAIN", "call: no Connected in 20s"),
                        outcome("tests/test_cli_process.py::test_exit[iter-0]", "failed", "c", "d", "e"),
                    ]
                }
            ),
        )

        result = self.report("system-tests", self.directory)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.summary_rows(),
            [
                "### System test flakes",
                "4 tests, 1 flaky (passed on retry), 1 failed every retry.",
                "| Flaky test | Runs needing a retry | Failed attempts | First failure messages |",
                "|---|---|---|---|",
                f"| `{scenario}[clean]` | 2 of 3 | 3 | call: no Connected in 20s; setup: EAGAIN |",
                "| Failed test | Runs failed | Failure messages |",
                "|---|---|---|",
                # Three different messages are kept for a test.
                "| `tests/test_cli_process.py::test_exit` | 2 of 2 | a; b; c |",
            ],
        )

    def test_system_tests_without_a_report_say_so(self) -> None:
        for directory in (self.directory, self.directory / "never-uploaded"):
            with self.subTest(directory=directory.name):
                self.summary.unlink(missing_ok=True)

                result = self.report("system-tests", directory)

                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(
                    self.summary_rows()[1:],
                    [
                        f"No test report found at `{directory}/**/test-outcomes.json`.",
                        "0 tests, 0 flaky (passed on retry), 0 failed every retry.",
                    ],
                )
                self.assertEqual(result.stdout, "")

    def test_annotation_keeps_a_message_on_one_line_and_names_at_most_twenty_tests(self) -> None:
        tests = [
            outcome(f"tests/test_rooms.py::test_room_{number:02d}[iter-0]", "flaky", "boom\r\n::error::injected")
            for number in range(25)
        ]
        self.write("run/test-outcomes.json", json.dumps({"tests": tests}))

        result = self.report("system-tests", self.directory)

        lines = result.stdout.splitlines()
        self.assertEqual(len(lines), 20)
        self.assertTrue(all(line.startswith("::warning title=Flaky test::") for line in lines))
        self.assertIn("boom%0D%0A::error::injected", lines[0])
        self.assertEqual(len([row for row in self.summary_rows() if row.startswith("| `tests/")]), 25)

    def test_summary_is_printed_without_a_summary_file(self) -> None:
        self.write("run/test-outcomes.json", json.dumps({"tests": [outcome("tests/a.py::test_a", "passed")]}))

        result = self.report("system-tests", self.directory, summary_file=False)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("1 tests, 0 flaky (passed on retry), 0 failed every retry.", result.stdout)
        self.assertFalse(self.summary.exists())

    def test_wrong_arguments_print_the_usage(self) -> None:
        for arguments in ((), ("nextest",), ("pytest", self.directory)):
            with self.subTest(arguments=arguments):
                result = self.report(*arguments)

                self.assertEqual(result.returncode, 2)
                self.assertIn("report_flakes.py system-tests <artifacts-dir>", result.stderr)

    def test_unreadable_report_warns_and_does_not_fail_the_step(self) -> None:
        reports = {
            "nextest cut off": ("nextest", "ci.xml", '<testsuites><testsuite name="core"><testcase'),
            "outcomes cut off": ("system-tests", "run/test-outcomes.json", '{"tests": [{"nodeid": "tests/a'),
            "outcomes without a test name": ("system-tests", "run/test-outcomes.json", '{"tests": [{}]}'),
            "outcomes of another shape": ("system-tests", "run/test-outcomes.json", '["tests/a.py::test_a"]'),
            "tests of another shape": ("system-tests", "run/test-outcomes.json", '{"tests": ["tests/a.py::test_a"]}'),
            "attempts that are not a number": (
                "system-tests",
                "run/test-outcomes.json",
                '{"tests": [{"nodeid": "tests/a.py::test_a", "failed_attempts": "two"}]}',
            ),
            "outcomes that are not text": ("system-tests", "run/test-outcomes.json", b'{"tests": "\xff\xfe"}'),
        }
        for label, (kind, name, content) in reports.items():
            with self.subTest(label):
                path = self.write(f"{label}/{name}", content)
                self.summary.unlink(missing_ok=True)

                result = self.report(kind, path if kind == "nextest" else self.directory / label)

                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertTrue(
                    result.stdout.startswith("::warning title=Flake report unavailable::"),
                    result.stdout,
                )
                self.assertEqual(len(result.stdout.splitlines()), 1)
                self.assertFalse(self.summary.exists())


if __name__ == "__main__":
    unittest.main()

