"""2026-12-18 network race audit: end-to-end recreations.

"""

from __future__ import annotations

import asyncio
from pathlib import Path

import pytest

from harness.process import CliProcess
from harness.scenario import ScenarioRunner
from harness.topology import NetworkProfile, TopologyManager

from .test_scenarios import (
    NETWORK_PROFILES,
    _generate_identity,
    cli_pair,
    topology,
)

__all__ = [
    "test_race_audit_call_controller_not_pinned_by_parked_chat_delivery",
    "test_race_audit_call_teardown_not_pinned_by_parked_statistics_post",
    "test_race_audit_command_unanswered_when_cli_exits_settles",
    "test_race_audit_end_call_stops_audio_test_and_shutdown_exits",
    "test_race_audit_removing_bystander_contact_keeps_active_call",
    "test_race_audit_shutdown_acked_while_call_ended_callback_is_parked",
    "test_race_audit_shutdown_during_accept_lookup",
]

async def _run_scenario_or_fail(
    scenario: str,
    actors: dict[str, CliProcess],
    finding: str,
    expectation: str,
) -> None:
    """Runs a scenario, naming the finding when it fails at its final step."""
    try:
        await _run_scenario_file(scenario, actors, {})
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
        "race_audit_shutdown_acked_while_call_ended_callback_is_parked.yaml",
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
        "race_audit_call_teardown_not_pinned_by_parked_statistics_post.yaml",
        cli_pair,
        "call-video-1",
        "the call's teardown waited on a parked statistics post, so CallEnded and the "
        "shutdown ack did not arrive",
    )


SCENARIOS_ROOT = Path(__file__).resolve().parents[1] / "scenarios"
# How long a correct CLI needs to acknowledge `end_call` and `shutdown`.
COMMAND_BOUND_SECONDS = 10.0


async def _run_scenario_file(
    name: str, actors: dict[str, CliProcess], extra_variables: dict[str, str]
) -> None:
    runner = ScenarioRunner()
    scenario = runner.load(SCENARIOS_ROOT / name)
    variables: dict[str, str] = {}
    for actor_name, actor in actors.items():
        if isinstance(actor.identity_peer_id, str):
            variables[f"{actor_name}.peer_id"] = actor.identity_peer_id
    variables.update(extra_variables)
    await runner.run(scenario, actors, initial_variables=variables)


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_race_audit_removing_bystander_contact_keeps_active_call(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """facade-1: deleting a contact outside the active call must not end it."""
    _ = topology, profile
    # The bystander is a saved contact whose owner is never online, which is
    # the common reason to delete one.
    offline = _generate_identity()
    try:
        await _run_scenario_file(
            "race_audit_remove_bystander_contact_during_call.yaml",
            cli_pair,
            {"offline.peer_id": offline.peer_id_hex},
        )
    except AssertionError as error:
        if "unexpected event" not in str(error):
            raise
        pytest.fail(
            "BUG facade-1: deleting the offline bystander ended the active call; "
            f"the call with the other contact had to survive: {error}",
            pytrace=False,
        )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_race_audit_end_call_stops_audio_test_and_shutdown_exits(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """cli-1: `end_call` and `shutdown` must be handled while `audio_test` runs."""
    _ = topology, profile
    alice = cli_pair["alice"]
    # Dispatched as a task: the ack of `audio_test` may legitimately arrive
    # only once the test ends.
    audio_test = asyncio.create_task(alice.send({"cmd": "audio_test"}))
    end_call = shutdown = None
    try:
        # Positive evidence that the loopback test is running: the statistics
        # collector posts every 100 ms. A failed start is a harness error.
        await alice.expect_event(
            lambda event: event.get("type") == "statistics", timeout=20.0
        )
        end_call = asyncio.create_task(alice.send({"cmd": "end_call"}))
        shutdown = asyncio.create_task(alice.send({"cmd": "shutdown"}))
        done, pending = await asyncio.wait(
            {audio_test, end_call, shutdown}, timeout=COMMAND_BOUND_SECONDS
        )
        outcomes = {
            name: (task.result() if task in done else None)
            for name, task in (
                ("end_call", end_call),
                ("shutdown", shutdown),
                ("audio_test", audio_test),
            )
        }
        acknowledged = {
            name: isinstance(outcome, dict) and outcome.get("ok") is True
            for name, outcome in outcomes.items()
        }
        assert not pending and all(acknowledged.values()), (
            "BUG cli-1: the end_call and shutdown sent while audio_test ran were never "
            f"acknowledged within {COMMAND_BOUND_SECONDS:.0f}s, because audio_test "
            f"blocks the sequential command loop; acknowledged={acknowledged} "
            f"outcomes={outcomes}"
        )
    finally:
        for task in (audio_test, end_call, shutdown):
            if task is not None and not task.done():
                task.cancel()


@pytest.mark.asyncio
async def test_race_audit_command_unanswered_when_cli_exits_settles(
    binaries: dict[str, str],
) -> None:
    """sys-1: a command the CLI exits without answering must settle its sender.

    Needs no network namespace: the CLI runs on the host with an ephemeral port.
    """
    cli = CliProcess(
        binary_path=binaries["cli"],
        namespace=None,
        listen_port=0,
        bind_addresses=["127.0.0.1"],
    )
    try:
        await cli.start()
        await cli.expect_event(
            lambda event: event.get("type") == "ready", timeout=COMMAND_BOUND_SECONDS
        )
        # The command loop breaks on shutdown and the dispatcher is aborted
        # with whatever is still queued, so `list_devices` is never answered.
        # This stands in for any CLI that exits with a command outstanding,
        # such as a crash during fixture setup.
        shutdown = asyncio.create_task(cli.send({"cmd": "shutdown"}))
        queued = asyncio.create_task(cli.send({"cmd": "list_devices"}))
        done, pending = await asyncio.wait(
            {shutdown, queued}, timeout=COMMAND_BOUND_SECONDS
        )
        exit_code = await cli.wait_exit(COMMAND_BOUND_SECONDS)
        assert shutdown in done and queued not in pending, (
            "BUG sys-1: the CLI exited with a command unanswered and left the sender of "
            "that command pending forever; a test that awaits send() directly hangs until "
            f"the job timeout instead of failing with the exit (exit code {exit_code})"
        )
    finally:
        await cli.terminate()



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
        "race_audit_call_controller_not_pinned_by_parked_chat_delivery.yaml",
        cli_pair,
        "call-video-2-1",
        "the call controller waited on a parked chat delivery, so the peer's hang-up was "
        "never read and CallEnded and the shutdown ack did not arrive",
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_race_audit_shutdown_during_accept_lookup(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """C2 (fix plan phase 1): a contact lookup parked in the accept worker must not pin shutdown."""
    _ = topology, profile
    await _run_scenario_or_fail(
        "race_audit_shutdown_during_accept_lookup.yaml",
        cli_pair,
        "C2",
        "shutdown waited for the frontend to identify the incoming peer",
    )
