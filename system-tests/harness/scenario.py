from __future__ import annotations

import asyncio
import json
import re
from pathlib import Path
from typing import Any

import yaml

from .process import CliProcess


class ScenarioRunner:
    _VAR_PATTERN = re.compile(r"\$\{([^}]+)\}")
    _DEFAULT_SEND_TIMEOUT_SECONDS = 20.0
    _STEP_KEYS = {"actor", "send", "send_timeout", "expect_ack", "expect_event", "expect_absent"}
    _CONCURRENT_STEP_KEYS = {"actor", "send", "send_timeout", "expect_ack"}
    _EVENT_KEYS = {"type", "timeout", "match"}

    def __init__(self) -> None:
        self._variables: dict[str, Any] = {}
        # Per actor, the number of output lines the scenario has dealt with: those
        # before its last command and up to the last event it waited for.
        self._seen_lines: dict[str, int] = {}

    def load(self, scenario_path: Path) -> dict[str, Any]:
        with scenario_path.open("r", encoding="utf-8") as handle:
            return yaml.safe_load(handle)

    def check(self, scenario: Any) -> None:
        """Fails for a scenario with a part that `run` would skip, such as a misspelled
        key. A scenario that checks nothing would pass."""
        if not isinstance(scenario, dict):
            raise AssertionError("scenario is malformed: it is not a mapping")
        problems = [
            f"unknown key {key!r}"
            for key in scenario
            if key not in ("name", "steps") and not str(key).startswith("x-")
        ]
        steps = scenario.get("steps")
        if not isinstance(steps, list) or not steps:
            problems.append("it has no steps")
            steps = []
        for number, step in enumerate(steps, start=1):
            problem = self._step_problem(step)
            if problem is not None:
                problems.append(f"step {number} {problem}")
        if problems:
            raise AssertionError("scenario is malformed: " + "; ".join(problems))

    def _step_problem(self, step: Any) -> str | None:
        if not isinstance(step, dict):
            return "is not a mapping"
        for action in ("concurrent", "restart_actor", "sleep"):
            if action in step:
                if len(step) > 1:
                    return f"has keys beside {action!r}"
                if action == "concurrent":
                    return self._concurrent_step_problem(step[action])
                return None

        unknown = sorted(set(step) - self._STEP_KEYS)
        if unknown:
            return f"has unknown keys {unknown}"
        if "actor" not in step:
            return "names no actor"
        if "send" not in step:
            if "expect_ack" in step or "send_timeout" in step:
                return "expects an ack without a send"
            if "expect_event" not in step and "expect_absent" not in step:
                return "does nothing"
        elif "expect_ack" not in step:
            return "sends without an expect_ack"
        for key in ("expect_event", "expect_absent"):
            if key in step:
                spec = step[key]
                if not isinstance(spec, dict):
                    return f"has an {key} that is not a mapping"
                unknown = sorted(set(spec) - self._EVENT_KEYS)
                if unknown:
                    return f"has unknown {key} keys {unknown}"
        return None

    def _concurrent_step_problem(self, substeps: Any) -> str | None:
        if not isinstance(substeps, list) or not substeps:
            return "lists no concurrent steps"
        for substep in substeps:
            if not isinstance(substep, dict):
                return "has a concurrent step that is not a mapping"
            unknown = sorted(set(substep) - self._CONCURRENT_STEP_KEYS)
            if unknown:
                return f"has unknown concurrent keys {unknown}"
            missing = sorted({"actor", "send", "expect_ack"} - set(substep))
            if missing:
                return f"has a concurrent step without {missing}"
        return None

    async def run(
        self,
        scenario: dict[str, Any],
        actors: dict[str, CliProcess],
        initial_variables: dict[str, Any] | None = None,
    ) -> None:
        self.check(scenario)
        if initial_variables:
            self._variables.update(initial_variables)

        for step in scenario["steps"]:
            if "concurrent" in step:
                await self._run_concurrent_step(step["concurrent"], actors)
                continue

            if "restart_actor" in step:
                await self._run_restart_actor_step(step["restart_actor"], actors)
                continue

            if "sleep" in step:
                # Settling delay only: never use it as positive synchronization.
                await asyncio.sleep(float(step["sleep"]))
                continue

            actor_name = step.get("actor")
            if actor_name not in actors:
                raise AssertionError(f"unknown actor '{actor_name}' in scenario")
            actor = actors[actor_name]

            if "send" in step:
                self._seen_lines[actor_name] = len(actor.stdout_lines())
                await self._run_send_step(
                    actor_name=actor_name,
                    actor=actor,
                    step=step,
                    actors=actors,
                )

            if "expect_event" in step:
                event_spec = self._resolve(step["expect_event"])
                timeout = float(event_spec.get("timeout", 10.0))
                expected_type = event_spec.get("type")
                subset = event_spec.get("match", {})

                def _predicate(event: dict[str, Any]) -> bool:
                    if expected_type and event.get("type") != expected_type:
                        return False
                    return self._matches_subset(subset, event)

                try:
                    event = await actor.expect_event(_predicate, timeout=timeout)
                except Exception as exc:
                    diagnostics = self._format_diagnostics(actors)
                    raise AssertionError(
                        f"event expectation failed for actor '{actor_name}': {exc}\n{diagnostics}"
                    ) from exc

                self._capture(actor_name, event)
                self._assert_subset(subset, event, f"{actor_name} event")
                # Lines read together with the event are behind it, and not yet seen.
                lines = actor.stdout_lines()
                self._seen_lines[actor_name] = next(
                    (index + 1 for index, line in enumerate(lines) if line is event),
                    len(lines),
                )

            if "expect_absent" in step:
                absent_spec = self._resolve(step["expect_absent"])
                window = float(absent_spec.get("timeout", 5.0))
                absent_type = absent_spec.get("type")
                absent_subset = absent_spec.get("match", {})
                baseline = self._seen_lines.get(actor_name, len(actor.stdout_lines()))
                await asyncio.sleep(window)
                for msg in actor.stdout_lines()[baseline:]:
                    if msg.get("kind") != "event":
                        continue
                    if absent_type and msg.get("type") != absent_type:
                        continue
                    if self._matches_subset(absent_subset, msg):
                        diagnostics = self._format_diagnostics(actors)
                        raise AssertionError(
                            f"unexpected event for actor '{actor_name}': "
                            f"{json.dumps(msg)}\n{diagnostics}"
                        )

    async def _run_send_step(
        self,
        actor_name: str,
        actor: CliProcess,
        step: dict[str, Any],
        actors: dict[str, CliProcess],
    ) -> dict[str, Any]:
        command = self._resolve(step["send"])
        send_timeout = float(step.get("send_timeout", self._DEFAULT_SEND_TIMEOUT_SECONDS))
        try:
            response = await asyncio.wait_for(actor.send(command), timeout=send_timeout)
        except asyncio.TimeoutError as exc:
            diagnostics = self._format_diagnostics(actors)
            raise AssertionError(
                f"send command timed out for actor '{actor_name}' after "
                f"{send_timeout:.1f}s.\n{diagnostics}"
            ) from exc
        self._capture(actor_name, response)
        expected = self._resolve(step["expect_ack"])
        try:
            self._assert_subset(expected, response, f"{actor_name} send response")
        except Exception as exc:
            diagnostics = self._format_diagnostics(actors)
            raise AssertionError(
                f"send expectation failed for actor '{actor_name}': {exc}\n{diagnostics}"
            ) from exc
        return response

    async def _run_concurrent_step(
        self, concurrent_steps: list[dict[str, Any]], actors: dict[str, CliProcess]
    ) -> None:
        prepared_steps: list[tuple[str, CliProcess, dict[str, Any], float]] = []
        for substep in concurrent_steps:
            actor_name = substep.get("actor")
            if actor_name not in actors:
                raise AssertionError(f"unknown actor '{actor_name}' in scenario")
            actor = actors[actor_name]
            self._seen_lines[actor_name] = len(actor.stdout_lines())
            command = self._resolve(substep["send"])
            send_timeout = float(
                substep.get("send_timeout", self._DEFAULT_SEND_TIMEOUT_SECONDS)
            )
            prepared_steps.append((actor_name, actor, command, send_timeout))

        send_tasks = [
            asyncio.wait_for(actor.send(command), timeout=send_timeout)
            for _, actor, command, send_timeout in prepared_steps
        ]

        try:
            responses = await asyncio.gather(*send_tasks)
        except asyncio.TimeoutError as exc:
            diagnostics = self._format_diagnostics(actors)
            raise AssertionError(
                f"concurrent send command timed out.\n{diagnostics}"
            ) from exc
        except Exception as exc:
            diagnostics = self._format_diagnostics(actors)
            raise AssertionError(
                f"concurrent send command failed: {exc}\n{diagnostics}"
            ) from exc

        for (actor_name, _, _, _), response, substep in zip(
            prepared_steps, responses, concurrent_steps
        ):
            self._capture(actor_name, response)
            expected = self._resolve(substep["expect_ack"])
            try:
                self._assert_subset(
                    expected, response, f"{actor_name} concurrent send response"
                )
            except Exception as exc:
                diagnostics = self._format_diagnostics(actors)
                raise AssertionError(
                    f"concurrent send expectation failed for actor '{actor_name}': "
                    f"{exc}\n{diagnostics}"
                ) from exc

    async def _run_restart_actor_step(
        self, actor_name: str, actors: dict[str, CliProcess]
    ) -> None:
        if actor_name not in actors:
            raise AssertionError(f"unknown actor '{actor_name}' in scenario")

        actor = actors[actor_name]
        prior_peer_id = actor.identity_peer_id
        await actor.restart()
        self._seen_lines.pop(actor_name, None)

        identity_key = self._variables.get(f"{actor_name}.identity_key_b64")
        if not isinstance(identity_key, str):
            raise AssertionError(
                f"missing scenario variable '{actor_name}.identity_key_b64' "
                "for restart_actor"
            )

        response = await actor.send(
            {"cmd": "set_identity", "args": {"key_b64": identity_key}}
        )
        self._assert_subset({"ok": True}, response, f"{actor_name} restart set_identity")
        actor.identity_peer_id = prior_peer_id
        if isinstance(prior_peer_id, str):
            self._variables[f"{actor_name}.peer_id"] = prior_peer_id

    def _capture(self, actor_name: str, payload: dict[str, Any]) -> None:
        for key, value in payload.items():
            self._variables[f"{actor_name}.{key}"] = value

        data = payload.get("data")
        if isinstance(data, dict):
            for key, value in data.items():
                self._variables[f"{actor_name}.{key}"] = value

    def _resolve(self, value: Any) -> Any:
        if isinstance(value, dict):
            return {key: self._resolve(val) for key, val in value.items()}
        if isinstance(value, list):
            return [self._resolve(item) for item in value]
        if isinstance(value, str):
            return self._resolve_string(value)
        return value

    def _resolve_string(self, value: str) -> Any:
        full_match = self._VAR_PATTERN.fullmatch(value)
        if full_match:
            key = full_match.group(1)
            if key not in self._variables:
                raise AssertionError(f"missing scenario variable '{key}'")
            return self._variables[key]

        def _replace(match: re.Match[str]) -> str:
            key = match.group(1)
            if key not in self._variables:
                raise AssertionError(f"missing scenario variable '{key}'")
            return str(self._variables[key])

        return self._VAR_PATTERN.sub(_replace, value)

    def _assert_subset(
        self, expected: dict[str, Any], actual: dict[str, Any], label: str
    ) -> None:
        if not self._matches_subset(expected, actual):
            raise AssertionError(
                f"{label} mismatch\nexpected subset: {json.dumps(expected)}\n"
                f"actual payload: {json.dumps(actual)}"
            )

    def _matches_subset(self, expected: Any, actual: Any) -> bool:
        if isinstance(expected, dict):
            if not isinstance(actual, dict):
                return False
            for key, value in expected.items():
                if key not in actual:
                    return False
                if not self._matches_subset(value, actual[key]):
                    return False
            return True

        if expected == "*":
            return actual is not None

        if isinstance(expected, list):
            if not expected:
                return isinstance(actual, list) and len(actual) == 0
            if isinstance(actual, list):
                for item in expected:
                    if item not in actual:
                        return False
                return True
            if isinstance(actual, dict):
                return any(self._matches_subset(item, actual) for item in expected)
            if len(expected) == 1:
                return expected[0] == actual
            if isinstance(actual, str):
                return any(str(item) in actual for item in expected)
            return actual in expected

        if isinstance(expected, str) and isinstance(actual, dict):
            return expected in actual

        return expected == actual

    def _format_diagnostics(self, actors: dict[str, CliProcess]) -> str:
        parts: list[str] = []
        for name, actor in actors.items():
            stdout = actor.stdout_lines()
            stderr = actor.stderr_lines()
            parts.append(
                f"== actor: {name} ==\n"
                f"stdout transcript: {json.dumps(stdout)}\n"
                f"stderr trace:\n" + "\n".join(stderr)
            )
        return "\n\n".join(parts)
