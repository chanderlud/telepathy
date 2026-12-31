"""Steps that fail when an event arrives."""

from __future__ import annotations

import asyncio

import pytest

from harness.process import CliProcess
from harness.scenario import ScenarioRunner
from tests.harness.scenario.scripted_actor import ScriptedActor, run_scenario, scenario_of


class _FakeActor(CliProcess):
    def __init__(self, messages: list[dict]) -> None:
        self.messages = messages

    def stdout_lines(self) -> list[dict]:
        return list(self.messages)

    def stderr_lines(self) -> list[str]:
        return []

    async def send(self, command: dict) -> dict:
        _ = command
        self.messages.append(
            {"kind": "event", "type": "forbidden", "source": "send"}
        )
        return {"kind": "ack", "ok": True}


@pytest.mark.asyncio
async def test_expect_absent_excludes_prebaseline_events_but_catches_send_event() -> None:
    actor = _FakeActor(
        [{"kind": "event", "type": "forbidden", "source": "old"}]
    )

    with pytest.raises(AssertionError, match='"source": "send"'):
        await ScenarioRunner().run(
            {
                "steps": [
                    {
                        "actor": "alice",
                        "send": {"cmd": "trigger"},
                        "expect_ack": {"ok": True},
                        "expect_absent": {"type": "forbidden", "timeout": 0},
                    }
                ]
            },
            {"alice": actor},
        )


@pytest.mark.asyncio
async def test_expect_absent_fails_for_event_emitted_during_step_observation() -> None:
    actor = _FakeActor([])

    async def append_event_during_window(_window: float) -> None:
        await original_sleep(0)
        actor.messages.append(
            {"kind": "event", "type": "forbidden", "source": "window"}
        )

    original_sleep = asyncio.sleep
    asyncio.sleep = append_event_during_window
    try:
        with pytest.raises(AssertionError, match="unexpected event"):
            await ScenarioRunner().run(
                {
                    "steps": [
                        {
                            "actor": "alice",
                            "expect_absent": {"type": "forbidden", "timeout": 0},
                        }
                    ]
                },
                {"alice": actor},
            )
    finally:
        asyncio.sleep = original_sleep


async def test_expect_absent_passes_when_only_other_events_arrive() -> None:
    ended = {"type": "call_state", "call_id": 3, "state": {"CallEnded": ["", False]}}
    alice = ScriptedActor(events={"end_call": [ended]})
    alice.emit({"type": "accept_call_prompt", "request_id": "3"})

    await run_scenario(
        scenario_of(
            {
                "actor": "alice",
                "send": {"cmd": "end_call"},
                "expect_ack": {"ok": True},
                "expect_absent": {"type": "accept_call_prompt", "timeout": 0},
            }
        ),
        alice=alice,
    )


async def test_expect_absent_after_an_event_ignores_what_came_before_it() -> None:
    alice = ScriptedActor(
        events={
            "end_call": [
                {"type": "statistics", "loss": 4800},
                {"type": "call_state", "call_id": 3, "state": {"CallEnded": ["", False]}},
            ]
        }
    )
    step = {
        "actor": "alice",
        "send": {"cmd": "end_call"},
        "expect_ack": {"ok": True},
        "expect_event": {"type": "call_state", "timeout": 1.0, "match": {"call_id": 3}},
        "expect_absent": {"type": "statistics", "timeout": 0},
    }

    await run_scenario(scenario_of(step), alice=alice)

    # A sample after the awaited event is inside the window.
    alice.events["end_call"].append({"type": "statistics", "loss": 0})
    with pytest.raises(AssertionError, match="unexpected event for actor 'alice'"):
        await run_scenario(scenario_of(step), alice=alice)


async def test_expect_absent_after_an_event_does_not_count_that_event() -> None:
    connected = {"type": "call_state", "call_id": 3, "state": "Connected"}
    alice = ScriptedActor(events={"start_call": [connected]})

    await run_scenario(
        scenario_of(
            {
                "actor": "alice",
                "send": {"cmd": "start_call"},
                "expect_ack": {"ok": True},
                "expect_event": {"type": "call_state", "timeout": 1.0, "match": {"state": "Connected"}},
                # The call must not connect a second time.
                "expect_absent": {"type": "call_state", "timeout": 0, "match": {"state": "Connected"}},
            }
        ),
        alice=alice,
    )


async def test_expect_absent_finds_the_event_behind_a_reply_and_other_events() -> None:
    class Callee(ScriptedActor):
        """Emits what happens after the reply to a command."""

        later: list[dict] = []

        async def send(self, command: dict) -> dict:
            reply = await super().send(command)
            for event in self.later:
                self.emit(event)
            return reply

    scenario = scenario_of(
        {
            "actor": "alice",
            "send": {"cmd": "start_call"},
            "expect_ack": {"ok": True},
            "expect_absent": {"type": "call_state", "timeout": 0, "match": {"state": "CallEnded"}},
        }
    )
    alice = Callee()
    alice.later = [
        {"type": "statistics", "loss": 0},
        {"type": "call_state", "call_id": 3, "state": "Connected"},
    ]

    await run_scenario(scenario, alice=alice)

    alice.later.append({"type": "call_state", "call_id": 3, "state": {"CallEnded": ["", False]}})
    with pytest.raises(AssertionError, match="unexpected event for actor 'alice'"):
        await run_scenario(scenario, alice=alice)


async def test_expect_absent_after_a_restart_reads_the_new_output() -> None:
    class Restarted(ScriptedActor):
        async def restart(self) -> None:
            await super().restart()
            # A restarted CLI starts a new record. This one ends a call a moment later.
            self._transcript.clear()
            ended = {"type": "call_state", "call_id": 3, "state": {"CallEnded": ["", False]}}
            asyncio.get_running_loop().call_later(0.02, self.emit, ended)

    alice = Restarted(events={"start_call": [{"type": "statistics", "loss": 0}] * 3})

    with pytest.raises(AssertionError, match="unexpected event for actor 'alice'"):
        await run_scenario(
            scenario_of(
                {"actor": "alice", "send": {"cmd": "start_call"}, "expect_ack": {"ok": True}},
                # The runner has now seen more lines than the new record will have.
                {"actor": "alice", "send": {"cmd": "set_muted"}, "expect_ack": {"ok": True}},
                {"restart_actor": "alice"},
                {
                    "actor": "alice",
                    "expect_absent": {
                        "type": "call_state",
                        "timeout": 0.2,
                        "match": {"state": "CallEnded"},
                    },
                },
            ),
            {"alice.identity_key_b64": "c2VjcmV0"},
            alice=alice,
        )


async def test_expect_absent_step_covers_everything_since_the_last_awaited_event() -> None:
    # The call ends in the same read as it connects, before the absence step starts.
    alice = ScriptedActor(
        events={
            "start_call": [
                {"type": "call_state", "call_id": 3, "state": "Connected"},
                {"type": "call_state", "call_id": 3, "state": {"CallEnded": ["reset", True]}},
            ]
        }
    )
    bob = ScriptedActor()

    with pytest.raises(AssertionError, match="unexpected event for actor 'alice'"):
        await run_scenario(
            scenario_of(
                {
                    "actor": "alice",
                    "send": {"cmd": "start_call"},
                    "expect_ack": {"ok": True},
                    "expect_event": {
                        "type": "call_state",
                        "timeout": 1.0,
                        "match": {"state": "Connected"},
                    },
                },
                {"actor": "bob", "send": {"cmd": "set_muted"}, "expect_ack": {"ok": True}},
                {
                    "actor": "alice",
                    "expect_absent": {
                        "type": "call_state",
                        "timeout": 0,
                        "match": {"state": "CallEnded"},
                    },
                },
            ),
            alice=alice,
            bob=bob,
        )


async def test_expect_absent_step_ignores_what_came_before_the_actors_last_command() -> None:
    alice = ScriptedActor()
    alice.emit({"type": "call_state", "call_id": 2, "state": {"CallEnded": ["", False]}})

    await run_scenario(
        scenario_of(
            {"actor": "alice", "send": {"cmd": "start_call"}, "expect_ack": {"ok": True}},
            {
                "actor": "alice",
                "expect_absent": {
                    "type": "call_state",
                    "timeout": 0,
                    "match": {"state": "CallEnded"},
                },
            },
        ),
        alice=alice,
    )
