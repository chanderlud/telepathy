"""Which files are a scenario."""

from __future__ import annotations

import pytest

from tests.harness.scenario.scripted_actor import ScriptedActor, run_scenario, scenario_of

_END_CALL = {"cmd": "end_call"}
_ACKED = {"ok": True}

# Each scenario has a part that the runner would skip, with the problem it must name.
_MALFORMED_SCENARIOS = {
    "not a mapping": (["steps"], "it is not a mapping"),
    "no steps": ({"name": "no steps"}, "it has no steps"),
    "empty steps": ({"name": "empty", "steps": []}, "it has no steps"),
    "steps that are no list": ({"steps": {"actor": "alice"}}, "it has no steps"),
    "misspelled steps": (
        {"stpes": [{"actor": "alice", "send": _END_CALL, "expect_ack": _ACKED}]},
        "unknown key 'stpes'; it has no steps",
    ),
    "step that is not a mapping": (scenario_of("alice sends end_call"), "step 1 is not a mapping"),
    "misspelled expect_event": (
        scenario_of({"actor": "alice", "expect_evnt": {"type": "call_state", "timeout": 1.0}}),
        "step 1 has unknown keys ['expect_evnt']",
    ),
    "misspelled expect_ack": (
        scenario_of({"actor": "alice", "send": _END_CALL, "expect_akc": {"ok": False}}),
        "step 1 has unknown keys ['expect_akc']",
    ),
    "step without an actor": (
        scenario_of({"send": _END_CALL, "expect_ack": _ACKED}),
        "step 1 names no actor",
    ),
    "step without an action": (scenario_of({"actor": "alice"}), "step 1 does nothing"),
    "expect_ack without send": (
        scenario_of({"actor": "alice", "expect_ack": _ACKED, "expect_event": {"type": "ready"}}),
        "step 1 expects an ack without a send",
    ),
    "send_timeout without send": (
        scenario_of({"actor": "alice", "send_timeout": 5.0, "expect_event": {"type": "ready"}}),
        "step 1 expects an ack without a send",
    ),
    "send without expect_ack": (
        scenario_of({"actor": "alice", "send": _END_CALL}),
        "step 1 sends without an expect_ack",
    ),
    "event that is not a mapping": (
        scenario_of({"actor": "alice", "expect_event": "ready"}),
        "step 1 has an expect_event that is not a mapping",
    ),
    "misspelled event field": (
        scenario_of({"actor": "alice", "expect_event": {"type": "ready", "timeuot": 1.0}}),
        "step 1 has unknown expect_event keys ['timeuot']",
    ),
    "misspelled absent field": (
        scenario_of({"actor": "alice", "expect_absent": {"tpye": "ready", "timeout": 0}}),
        "step 1 has unknown expect_absent keys ['tpye']",
    ),
    "concurrent without steps": (scenario_of({"concurrent": []}), "step 1 lists no concurrent steps"),
    "concurrent step that is not a mapping": (
        scenario_of({"concurrent": ["alice"]}),
        "step 1 has a concurrent step that is not a mapping",
    ),
    "concurrent without send": (
        scenario_of({"concurrent": [{"actor": "alice", "expect_ack": _ACKED}]}),
        "step 1 has a concurrent step without ['send']",
    ),
    "concurrent without expect_ack": (
        scenario_of({"concurrent": [{"actor": "alice", "send": _END_CALL}]}),
        "step 1 has a concurrent step without ['expect_ack']",
    ),
    "concurrent with an event": (
        scenario_of(
            {
                "concurrent": [
                    {"actor": "alice", "send": _END_CALL, "expect_ack": _ACKED, "expect_event": {}}
                ]
            }
        ),
        "step 1 has unknown concurrent keys ['expect_event']",
    ),
    "sleep with a send": (
        scenario_of({"sleep": 0, "actor": "alice", "send": _END_CALL, "expect_ack": _ACKED}),
        "step 1 has keys beside 'sleep'",
    ),
    "restart with a send": (
        scenario_of({"restart_actor": "alice", "send": _END_CALL}),
        "step 1 has keys beside 'restart_actor'",
    ),
    "two problems after a good step": (
        scenario_of(
            {"actor": "alice", "send": _END_CALL, "expect_ack": _ACKED},
            {"actor": "alice"},
            {"actor": "alice", "send": _END_CALL},
        ),
        "scenario is malformed: step 2 does nothing; step 3 sends without an expect_ack",
    ),
}


@pytest.mark.parametrize(
    ("scenario", "problem"), _MALFORMED_SCENARIOS.values(), ids=list(_MALFORMED_SCENARIOS)
)
async def test_scenario_with_a_part_the_runner_would_skip_fails(
    scenario: object, problem: str
) -> None:
    alice = ScriptedActor()
    alice.emit({"type": "ready", "version": "0.1.0"})

    with pytest.raises(AssertionError, match="scenario is malformed: ") as refused:
        await run_scenario(scenario, alice=alice)

    assert problem in str(refused.value)
    assert alice.sent == [], "nothing runs before the whole scenario is checked"


async def test_scenario_may_carry_a_name_and_extension_keys() -> None:
    alice = ScriptedActor()

    await run_scenario(
        {
            "name": "anchors",
            "x-shared-ack": {"ok": True},
            "steps": [{"actor": "alice", "send": _END_CALL, "expect_ack": {"ok": True}}],
        },
        alice=alice,
    )

    assert alice.sent == [_END_CALL]
