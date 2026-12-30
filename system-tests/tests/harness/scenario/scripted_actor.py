"""Runs a scenario against actors that answer from a script."""

from __future__ import annotations

import asyncio

from harness.process import CliProcess
from harness.scenario import ScenarioRunner


class ScriptedActor(CliProcess):
    """Answers each command with the reply and the events written for it."""

    def __init__(
        self,
        replies: dict[str, dict] | None = None,
        events: dict[str, list[dict]] | None = None,
        never_answers: tuple[str, ...] = (),
    ) -> None:
        self.replies = replies or {}
        self.events = events or {}
        self.never_answers = never_answers
        self.sent: list[dict] = []
        self.restarts = 0
        self.identity_peer_id = None
        self._transcript: list[dict] = []
        self._queue: asyncio.Queue[dict] = asyncio.Queue()

    def emit(self, event: dict) -> None:
        event = {"kind": "event", **event}
        self._transcript.append(event)
        self._queue.put_nowait(event)

    def stdout_lines(self) -> list[dict]:
        return list(self._transcript)

    def stderr_lines(self) -> list[str]:
        return ["a line of the stderr trace"]

    async def send(self, command: dict) -> dict:
        self.sent.append(command)
        cmd = command["cmd"]
        if cmd in self.never_answers:
            await asyncio.Event().wait()
        for event in self.events.get(cmd, []):
            self.emit(event)
        reply = {"kind": "ack", "id": f"{cmd}-1", "ok": True} | self.replies.get(cmd, {})
        self._transcript.append(reply)
        return reply

    async def expect_event(self, predicate, timeout: float) -> dict:
        async def next_match() -> dict:
            while True:
                event = await self._queue.get()
                if predicate(event):
                    return event

        return await asyncio.wait_for(next_match(), timeout)

    async def restart(self) -> None:
        self.restarts += 1
        self.identity_peer_id = None


def scenario_of(*steps: dict) -> dict:
    return {"name": "written in the test", "steps": list(steps)}


async def run_scenario(scenario: dict, variables: dict | None = None, **actors: CliProcess) -> None:
    await ScenarioRunner().run(scenario, actors, initial_variables=variables)
