"""Steps that restart an actor or sleep, and steps for an actor that does not exist."""

from __future__ import annotations

import asyncio

import pytest

from tests.harness.scenario.scripted_actor import ScriptedActor, run_scenario, scenario_of


async def test_restart_actor_restores_the_identity_it_had() -> None:
    alice = ScriptedActor()
    alice.identity_peer_id = "5a1f11ff"

    await run_scenario(
        scenario_of(
            {"restart_actor": "alice"},
            {
                "actor": "alice",
                "send": {"cmd": "echo", "args": {"peer": "${alice.peer_id}"}},
                "expect_ack": {"ok": True},
            },
        ),
        {"alice.identity_key_b64": "c2VjcmV0", "alice.peer_id": "stale"},
        alice=alice,
    )

    assert alice.restarts == 1
    assert alice.sent[0] == {"cmd": "set_identity", "args": {"key_b64": "c2VjcmV0"}}
    assert alice.identity_peer_id == "5a1f11ff"
    assert alice.sent[1]["args"] == {"peer": "5a1f11ff"}


async def test_restart_actor_fails_without_a_key_or_when_the_identity_is_refused() -> None:
    with pytest.raises(
        AssertionError, match="missing scenario variable 'alice.identity_key_b64'"
    ):
        await run_scenario(scenario_of({"restart_actor": "alice"}), alice=ScriptedActor())

    refused = ScriptedActor(replies={"set_identity": {"ok": False, "error": "bad key"}})
    with pytest.raises(AssertionError, match="alice restart set_identity mismatch"):
        await run_scenario(
            scenario_of({"restart_actor": "alice"}),
            {"alice.identity_key_b64": "c2VjcmV0"},
            alice=refused,
        )


async def test_sleep_step_waits_before_the_next_step() -> None:
    alice = ScriptedActor()
    started = asyncio.get_running_loop().time()

    await run_scenario(
        scenario_of(
            {"sleep": 0.2},
            {"actor": "alice", "send": {"cmd": "end_call"}, "expect_ack": {"ok": True}},
        ),
        alice=alice,
    )

    assert asyncio.get_running_loop().time() - started >= 0.2
    assert [command["cmd"] for command in alice.sent] == ["end_call"]


@pytest.mark.parametrize(
    "step",
    [
        {"actor": "mallory", "send": {"cmd": "end_call"}, "expect_ack": {"ok": True}},
        {
            "concurrent": [
                {"actor": "mallory", "send": {"cmd": "end_call"}, "expect_ack": {"ok": True}}
            ]
        },
        {"restart_actor": "mallory"},
    ],
    ids=["step", "concurrent", "restart"],
)
async def test_unknown_actor_fails(step: dict) -> None:
    alice = ScriptedActor()

    with pytest.raises(AssertionError, match="unknown actor 'mallory'"):
        await run_scenario(scenario_of(step), alice=alice)
    assert alice.sent == []
