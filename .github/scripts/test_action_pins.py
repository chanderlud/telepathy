#!/usr/bin/env python3
"""Rejects third-party actions that are not pinned to a commit.

A tag or branch can be moved to other code. GitHub's own actions are exempt,
because GitHub also runs the job.

Run with: python3 .github/scripts/test_action_pins.py
"""

from __future__ import annotations

import re
import unittest
from collections.abc import Iterator
from pathlib import Path

import yaml

WORKFLOWS = Path(__file__).resolve().parents[1] / "workflows"


def used_actions() -> Iterator[tuple[str, str]]:
    """Yields each workflow with every action or reusable workflow it calls."""
    for path in sorted(WORKFLOWS.glob("*.y*ml")):
        workflow = yaml.safe_load(path.read_text(encoding="utf-8"))
        for job in workflow["jobs"].values():
            for caller in [job, *job.get("steps", [])]:
                if "uses" in caller:
                    yield path.name, caller["uses"]
    for path in sorted((WORKFLOWS.parent / "actions").rglob("action.y*ml")):
        action = yaml.safe_load(path.read_text(encoding="utf-8"))
        for step in action["runs"].get("steps", []):
            if "uses" in step:
                yield str(path.relative_to(WORKFLOWS.parent)), step["uses"]


class ActionPinsTest(unittest.TestCase):
    def test_no_third_party_action_uses_a_movable_name(self) -> None:
        actions = list(used_actions())
        movable = [
            f"{workflow}: {action}"
            for workflow, action in actions
            if not action.startswith(("./", "actions/"))
            and not re.search(r"@[0-9a-f]{40}$", action)
        ]

        self.assertTrue(actions, "The scan found no actions, so it checks nothing.")
        self.assertEqual(movable, [])


if __name__ == "__main__":
    unittest.main()
