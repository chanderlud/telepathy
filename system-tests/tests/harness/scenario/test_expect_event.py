"""Steps that wait for an event, and what counts as a match."""

from __future__ import annotations

import pytest

from harness.scenario import ScenarioRunner
from tests.harness.scenario.scripted_actor import ScriptedActor, run_scenario, scenario_of


def test_matches_subset_accepts_tagged_enum_alternatives() -> None:
    runner = ScenarioRunner()

    assert runner._matches_subset(
        ["Connecting", "Connected"], {"Connected": {"peer_id": "peer-alpha"}}
    )
    assert runner._matches_subset(["Connecting", "Connected"], "Connecting")
    assert not runner._matches_subset(
        ["Connecting", "Connected"], {"Disconnected": {"reason": "closed"}}
    )
    assert runner._matches_subset(["alpha", "beta"], ["beta", "alpha", "gamma"])


def test_matches_subset_compares_each_shape_of_expectation() -> None:
    matches = ScenarioRunner()._matches_subset
    ended = {"state": {"CallEnded": ["hung up", False]}}

    # A dict is a subset, at every depth.
    assert matches({"ok": True}, {"ok": True, "id": "7"})
    assert not matches({"ok": True}, {"ok": False, "id": "7"})
    assert not matches({"error": "busy"}, {"ok": False})
    assert not matches({"ok": True}, "ok")
    assert matches({"state": {"CallEnded": ["hung up", False]}}, ended)
    assert not matches({"state": {"CallEnded": ["hung up", True]}}, ended)

    # "*" takes any value except null, and a missing key is not a value.
    assert matches({"version": "*"}, {"version": "0.1.0"})
    assert matches({"version": "*"}, {"version": 0})
    assert not matches({"version": "*"}, {"version": None})
    assert not matches({"version": "*"}, {})

    # An empty list is only an empty list.
    assert matches({"members": []}, {"members": []})
    assert not matches({"members": []}, {"members": ["Zoë"]})
    assert not matches({"members": []}, {"members": None})
    # Every listed item is in the list.
    assert not matches(["alpha", "delta"], ["beta", "alpha", "gamma"])
    # One item compares by value, several are alternatives.
    assert matches({"call_id": [3]}, {"call_id": 3})
    assert not matches({"call_id": [3]}, {"call_id": 4})
    assert matches({"call_id": [3, 4]}, {"call_id": 4})
    assert not matches({"call_id": [3, 4]}, {"call_id": 5})
    assert matches({"error": ["busy", "active"]}, {"error": "A call is already active"})
    assert not matches({"error": ["busy", "declined"]}, {"error": "A call is already active"})

    # A string names the variant of a tagged enum.
    assert matches({"status": "Connected"}, {"status": {"Connected": {"relayed": True}}})
    assert not matches({"status": "Connected"}, {"status": {"Connecting": None}})
    assert not matches({"status": "Connected"}, {"status": "Connecting"})
    # One string compares by value, never as a part of the actual one.
    assert not matches({"state": "Ended"}, {"state": "CallEnded"})
    assert not matches({"state": ["Ended"]}, {"state": "CallEnded"})


async def test_expect_event_waits_for_the_matching_event_and_captures_it() -> None:
    alice = ScriptedActor(
        events={
            "start_call": [
                {"type": "call_state", "call_id": 3, "state": "Waiting"},
                {"type": "session_status", "peer": "5a1f11ff", "status": "Connecting"},
                {"type": "call_state", "call_id": 4, "state": "Connected"},
            ]
        }
    )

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
            {
                "actor": "alice",
                "send": {"cmd": "end_call", "args": {"call_id": "${alice.call_id}"}},
                "expect_ack": {"ok": True},
            },
        ),
        alice=alice,
    )

    assert alice.sent[1] == {"cmd": "end_call", "args": {"call_id": 4}}


@pytest.mark.parametrize(
    "expectation",
    [
        {"type": "call_state", "timeout": 0.1, "match": {"state": "Connected"}},
        {"type": "accept_call_prompt", "timeout": 0.1, "match": {"call_id": 3}},
    ],
    ids=["another state", "another type"],
)
async def test_expect_event_fails_when_no_event_matches(expectation: dict) -> None:
    alice = ScriptedActor(
        events={"start_call": [{"type": "call_state", "call_id": 3, "state": "Waiting"}]}
    )

    with pytest.raises(
        AssertionError, match="event expectation failed for actor 'alice'"
    ) as failure:
        await run_scenario(
            scenario_of(
                {
                    "actor": "alice",
                    "send": {"cmd": "start_call"},
                    "expect_ack": {"ok": True},
                    "expect_event": expectation,
                }
            ),
            alice=alice,
        )

    assert '"state": "Waiting"' in str(failure.value), "the transcript is in the diagnostics"
