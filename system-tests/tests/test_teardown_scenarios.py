"""Calls and the CLI tear down promptly.

Two CLIs in network namespaces: a frontend callback parked by the harness
(a statistics post, a chat delivery or the terminal CallEnded) never pins a
call's teardown or shutdown. Each test recreates a finding from
docs/findings/2026-12-18-network-race-audit/ and names it on failure.
"""

from __future__ import annotations

from pathlib import Path

import pytest

from harness.process import CliProcess
from harness.scenario import ScenarioRunner
from harness.topology import NetworkProfile, TopologyManager

from .test_scenarios import (
    NETWORK_PROFILES,
    cli_pair,
    topology,
)

__all__ = [
    "test_race_audit_call_controller_not_pinned_by_parked_chat_delivery",
    "test_race_audit_call_teardown_not_pinned_by_parked_statistics_post",
    "test_race_audit_shutdown_acked_while_call_ended_callback_is_parked",
]

SCENARIOS_ROOT = Path(__file__).resolve().parents[1] / "scenarios"


async def _run_scenario_or_fail(
    scenario: str,
    actors: dict[str, CliProcess],
    finding: str,
    expectation: str,
) -> None:
    """Runs a scenario, naming the finding when it fails at its final step."""
    runner = ScenarioRunner()
    variables = {
        f"{name}.peer_id": actor.identity_peer_id
        for name, actor in actors.items()
        if isinstance(actor.identity_peer_id, str)
    }
    try:
        await runner.run(
            runner.load(SCENARIOS_ROOT / scenario), actors, initial_variables=variables
        )
    except AssertionError as error:
        pytest.fail(f"BUG {finding}: {expectation}: {error}", pytrace=False)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_race_audit_shutdown_acked_while_call_ended_callback_is_parked(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """session-3 (room-media-1 on the room path): a parked CallEnded pins shutdown."""
    _ = topology, profile
    await _run_scenario_or_fail(
        "shutdown_acked_while_call_ended_callback_is_parked.yaml",
        cli_pair,
        "session-3",
        "shutdown() was not acknowledged while the terminal CallEnded delivery was "
        "parked; the manager drain joins the session worker that awaits the callback",
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_race_audit_call_teardown_not_pinned_by_parked_statistics_post(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """call-video-1: a parked statistics post holds the whole call teardown."""
    _ = topology, profile
    await _run_scenario_or_fail(
        "call_teardown_not_pinned_by_parked_statistics_post.yaml",
        cli_pair,
        "call-video-1",
        "the call's teardown waited on a parked statistics post, so CallEnded and the "
        "shutdown ack did not arrive",
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_race_audit_call_controller_not_pinned_by_parked_chat_delivery(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """call-video-2-1: a parked chat delivery freezes the call controller."""
    _ = topology, profile
    await _run_scenario_or_fail(
        "call_controller_not_pinned_by_parked_chat_delivery.yaml",
        cli_pair,
        "call-video-2-1",
        "the call controller waited on a parked chat delivery, so the peer's hang-up was "
        "never read and CallEnded and the shutdown ack did not arrive",
    )
