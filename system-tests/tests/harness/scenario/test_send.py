"""Steps that send commands."""

from __future__ import annotations

import asyncio

import pytest

from tests.harness.scenario.scripted_actor import ScriptedActor, run_scenario, scenario_of


async def test_send_step_checks_the_ack_and_captures_it() -> None:
    alice = ScriptedActor(
        replies={"list_devices": {"kind": "result", "data": {"supported": False}}}
    )

    await run_scenario(
        scenario_of(
            {"actor": "alice", "send": {"cmd": "list_devices"}, "expect_ack": {"kind": "result"}},
            # Reply fields and result data are variables for the steps after it.
            {
                "actor": "alice",
                "send": {
                    "cmd": "echo",
                    "args": {"id": "${alice.id}", "supported": "${alice.supported}"},
                },
                "expect_ack": {"ok": True},
            },
        ),
        alice=alice,
    )

    assert alice.sent[1] == {"cmd": "echo", "args": {"id": "list_devices-1", "supported": False}}


async def test_send_step_fails_on_another_ack() -> None:
    alice = ScriptedActor(
        replies={"start_call": {"ok": False, "error": "A call is already active"}}
    )

    with pytest.raises(
        AssertionError, match="send expectation failed for actor 'alice'"
    ) as failure:
        await run_scenario(
            scenario_of({"actor": "alice", "send": {"cmd": "start_call"}, "expect_ack": {"ok": True}}),
            alice=alice,
        )

    message = str(failure.value)
    assert '"error": "A call is already active"' in message
    # The diagnostics carry every actor's output.
    assert "== actor: alice ==" in message and "a line of the stderr trace" in message


async def test_send_step_fails_when_the_cli_does_not_answer() -> None:
    alice = ScriptedActor(never_answers=("restart_manager",))

    with pytest.raises(
        AssertionError, match=r"send command timed out for actor 'alice' after 0\.1s"
    ):
        await run_scenario(
            scenario_of(
                {
                    "actor": "alice",
                    "send": {"cmd": "restart_manager"},
                    "send_timeout": 0.1,
                    "expect_ack": {"ok": True},
                }
            ),
            alice=alice,
        )


async def test_expected_ack_can_name_a_variable() -> None:
    alice = ScriptedActor(
        replies={"start_session": {"ok": False, "error": "unknown peer 5a1f11ff"}}
    )
    step = {
        "actor": "alice",
        "send": {"cmd": "start_session"},
        "expect_ack": {"ok": False, "error": "unknown peer ${bob.peer_id}"},
    }

    await run_scenario(scenario_of(step), {"bob.peer_id": "5a1f11ff"}, alice=alice)
    with pytest.raises(AssertionError, match="send expectation failed"):
        await run_scenario(scenario_of(step), {"bob.peer_id": "d51fd0c0"}, alice=alice)


async def test_variables_fill_whole_values_and_parts_of_strings() -> None:
    alice = ScriptedActor()

    await run_scenario(
        scenario_of(
            {
                "actor": "alice",
                "send": {
                    "cmd": "join_room",
                    "args": {
                        "members": ["${bob.peer_id}", "peer:${carol.port}"],
                        "wait": "${wait}",
                    },
                },
                "expect_ack": {"ok": True},
            }
        ),
        {"bob.peer_id": "5a1f11ff", "carol.port": 40142, "wait": False},
        alice=alice,
    )

    assert alice.sent == [
        {"cmd": "join_room", "args": {"members": ["5a1f11ff", "peer:40142"], "wait": False}}
    ]


@pytest.mark.parametrize("value", ["${dave.peer_id}", "peer:${dave.peer_id}"])
async def test_missing_variable_fails(value: str) -> None:
    alice = ScriptedActor()

    with pytest.raises(AssertionError, match="missing scenario variable 'dave.peer_id'"):
        await run_scenario(
            scenario_of(
                {
                    "actor": "alice",
                    "send": {"cmd": "start_session", "args": {"contact_id": value}},
                    "expect_ack": {"ok": True},
                }
            ),
            alice=alice,
        )
    assert alice.sent == []


async def test_concurrent_step_sends_to_every_actor_before_any_answers() -> None:
    both_dialed = asyncio.Event()

    class Dialer(ScriptedActor):
        async def send(self, command: dict) -> dict:
            self.sent.append(command)
            if command["cmd"] != "start_session":
                return {"kind": "ack", "ok": True}
            if alice.sent and bob.sent:
                both_dialed.set()
            # Each side only answers once the other has dialed too.
            await both_dialed.wait()
            return {"kind": "ack", "ok": True, "dialed": command["args"]["contact_id"]}

    alice, bob = Dialer(), Dialer()

    await asyncio.wait_for(
        run_scenario(
            scenario_of(
                {
                    "concurrent": [
                        {
                            "actor": "alice",
                            "send": {
                                "cmd": "start_session",
                                "args": {"contact_id": "${bob.name}"},
                            },
                            "expect_ack": {"ok": True, "dialed": "${bob.name}"},
                        },
                        {
                            "actor": "bob",
                            "send": {"cmd": "start_session", "args": {"contact_id": "alice"}},
                            "expect_ack": {"ok": True},
                        },
                    ]
                },
                # Each actor's reply is captured under its own name.
                {
                    "actor": "alice",
                    "send": {
                        "cmd": "echo",
                        "args": {"mine": "${alice.dialed}", "theirs": "${bob.dialed}"},
                    },
                    "expect_ack": {"ok": True},
                },
            ),
            {"bob.name": "bob"},
            alice=alice,
            bob=bob,
        ),
        5,
    )

    assert alice.sent[1]["args"] == {"mine": "bob", "theirs": "alice"}


async def test_concurrent_step_fails_on_another_ack_a_timeout_or_an_error() -> None:
    def scenario(**bob_step: object) -> dict:
        return scenario_of(
            {
                "concurrent": [
                    {"actor": "alice", "send": {"cmd": "start_call"}, "expect_ack": {"ok": True}},
                    {
                        "actor": "bob",
                        "send": {"cmd": "start_call"},
                        "expect_ack": {"ok": True},
                        **bob_step,
                    },
                ]
            }
        )

    refused = ScriptedActor(replies={"start_call": {"ok": False, "error": "busy"}})
    with pytest.raises(
        AssertionError, match="concurrent send expectation failed for actor 'bob'"
    ):
        await run_scenario(scenario(), alice=ScriptedActor(), bob=refused)

    silent = ScriptedActor(never_answers=("start_call",))
    with pytest.raises(AssertionError, match="concurrent send command timed out"):
        await run_scenario(scenario(send_timeout=0.1), alice=ScriptedActor(), bob=silent)

    class Exited(ScriptedActor):
        async def send(self, command: dict) -> dict:
            raise RuntimeError("CLI stdout closed (exit code 101)")

    with pytest.raises(
        AssertionError, match=r"concurrent send command failed: CLI stdout closed"
    ):
        await run_scenario(scenario(), alice=ScriptedActor(), bob=Exited())
