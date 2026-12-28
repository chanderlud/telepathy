#!/usr/bin/env python3
"""Reports flaky tests from CI runs without changing the job result.

A test is flaky when it failed at least one attempt and then passed on a retry.
Retries keep flaky tests from blocking a PR; this report keeps them visible in
the job summary and as warning annotations. Hard failures (every attempt
failed) are listed too, but the test runner's own exit status fails the job.

Usage:
  report_flakes.py nextest <junit.xml>...
  report_flakes.py system-tests <artifacts-dir>
"""

from __future__ import annotations

import json
import os
import re
import sys
import xml.etree.ElementTree as ET
from dataclasses import dataclass, field
from pathlib import Path

MAX_REASONS = 3
MAX_ANNOTATIONS = 20
# System tests repeat each scenario as [iter-N-<profile>]; fold the iterations.
ITERATION_PARAM = re.compile(r"\[iter-\d+-?([^\]]*)\]")


@dataclass
class TestHistory:
    name: str
    flaky_runs: int = 0
    failed_runs: int = 0
    failed_attempts: int = 0
    total_runs: int = 0
    reasons: list[str] = field(default_factory=list)

    def add_reason(self, reason: str) -> None:
        reason = reason.strip()
        if reason and reason not in self.reasons and len(self.reasons) < MAX_REASONS:
            self.reasons.append(reason)


def _junit_headline(element: ET.Element) -> str:
    text = (element.text or "").strip().splitlines()
    for index, line in enumerate(text):
        if " panicked at " in line and index + 1 < len(text):
            return text[index + 1].strip()
    message = element.get("message") or ""
    return message or (text[0] if text else element.tag)


def collect_nextest(paths: list[Path]) -> tuple[dict[str, TestHistory], list[str]]:
    histories: dict[str, TestHistory] = {}
    missing = []
    for path in paths:
        if not path.is_file():
            missing.append(str(path))
            continue
        for case in ET.parse(path).getroot().iter("testcase"):
            name = f"{case.get('classname', '')} {case.get('name', '')}".strip()
            history = histories.setdefault(name, TestHistory(name))
            history.total_runs += 1
            flaky = [child for child in case if child.tag in ("flakyFailure", "flakyError")]
            hard = [child for child in case if child.tag in ("failure", "error")]
            reruns = [child for child in case if child.tag in ("rerunFailure", "rerunError")]
            if hard:
                history.failed_runs += 1
                history.failed_attempts += len(hard) + len(reruns)
            elif flaky:
                history.flaky_runs += 1
                history.failed_attempts += len(flaky)
            for child in flaky + hard + reruns:
                history.add_reason(_junit_headline(child))
    return histories, missing


def collect_system_tests(root: Path) -> tuple[dict[str, TestHistory], list[str]]:
    histories: dict[str, TestHistory] = {}
    reports = sorted(root.rglob("test-outcomes.json")) if root.is_dir() else []
    if not reports:
        return histories, [str(root / "**" / "test-outcomes.json")]
    for report in reports:
        payload = json.loads(report.read_text(encoding="utf-8"))
        for test in payload.get("tests", []):
            name = ITERATION_PARAM.sub(
                lambda match: f"[{match.group(1)}]" if match.group(1) else "", test["nodeid"]
            )
            history = histories.setdefault(name, TestHistory(name))
            history.total_runs += 1
            history.failed_attempts += int(test.get("failed_attempts", 0))
            if test.get("outcome") == "flaky":
                history.flaky_runs += 1
            elif test.get("outcome") == "failed":
                history.failed_runs += 1
            for reason in test.get("failure_reasons", []):
                history.add_reason(reason)
    return histories, []


def _escape_cell(value: str) -> str:
    return value.replace("|", "\\|").replace("\n", " ")


def _escape_annotation(value: str) -> str:
    return value.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def _code(value: str) -> str:
    return "`" + _escape_cell(value).replace("`", "'") + "`"


def render(
    title: str, histories: dict[str, TestHistory], missing: list[str]
) -> tuple[str, list[str]]:
    flaky = sorted(
        (h for h in histories.values() if h.flaky_runs and not h.failed_runs),
        key=lambda h: (-h.flaky_runs, h.name),
    )
    failed = sorted((h for h in histories.values() if h.failed_runs), key=lambda h: h.name)
    lines = [f"### {title}", ""]
    if missing:
        lines += ["No test report found at " + ", ".join(_code(m) for m in missing) + ".", ""]
    lines += [
        f"{len(histories)} tests, {len(flaky)} flaky (passed on retry), "
        f"{len(failed)} failed every retry.",
        "",
    ]
    if flaky:
        lines += [
            "| Flaky test | Runs needing a retry | Failed attempts | First failure messages |",
            "|---|---|---|---|",
        ]
        for history in flaky:
            lines.append(
                f"| {_code(history.name)} | {history.flaky_runs} of {history.total_runs} "
                f"| {history.failed_attempts} | {_escape_cell('; '.join(history.reasons))} |"
            )
        lines.append("")
    if failed:
        lines += ["| Failed test | Runs failed | Failure messages |", "|---|---|---|"]
        for history in failed:
            lines.append(
                f"| {_code(history.name)} | {history.failed_runs} of {history.total_runs} "
                f"| {_escape_cell('; '.join(history.reasons))} |"
            )
        lines.append("")
    annotations = [
        "::warning title=Flaky test::"
        + _escape_annotation(
            f"{history.name} needed a retry in {history.flaky_runs} of {history.total_runs} "
            f"runs: " + "; ".join(history.reasons)
        )
        for history in flaky[:MAX_ANNOTATIONS]
    ]
    return "\n".join(lines) + "\n", annotations


def main(argv: list[str]) -> int:
    if len(argv) < 2 or argv[0] not in ("nextest", "system-tests"):
        print(__doc__, file=sys.stderr)
        return 2
    try:
        if argv[0] == "nextest":
            histories, missing = collect_nextest([Path(arg) for arg in argv[1:]])
            title = "Rust test flakes (nextest)"
        else:
            histories, missing = collect_system_tests(Path(argv[1]))
            title = "System test flakes"
        summary, annotations = render(title, histories, missing)
    except Exception as error:  # noqa: BLE001
        # A broken report must not turn a green run red, but it should be loud. A report
        # can be cut off or have another shape, so no list of error types covers it.
        detail = f"{type(error).__name__}: {error}"
        print(f"::warning title=Flake report unavailable::{_escape_annotation(detail)}")
        return 0
    for annotation in annotations:
        print(annotation)
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary_path:
        with open(summary_path, "a", encoding="utf-8") as handle:
            handle.write(summary)
    else:
        print(summary)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
