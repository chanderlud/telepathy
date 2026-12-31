"""Runs the files in scenarios/ with CLIs that have an identity."""

from __future__ import annotations

from pathlib import Path

from harness.clients.identity import Identity
from harness.process import CliProcess
from harness.scenario import ScenarioRunner

SCENARIOS_ROOT = Path(__file__).resolve().parents[2] / "scenarios"


async def run_scenario(name: str, actors: dict[str, CliProcess]) -> None:
    runner = ScenarioRunner()
    scenario = runner.load(SCENARIOS_ROOT / name)
    variables: dict[str, str] = {}
    for actor_name, actor in actors.items():
        peer_id = actor.identity_peer_id
        if isinstance(peer_id, str):
            variables[f"{actor_name}.peer_id"] = peer_id
        identity = actor.identity
        if isinstance(identity, Identity):
            variables[f"{actor_name}.identity_key_b64"] = identity.secret_key_b64
    await runner.run(scenario, actors, initial_variables=variables)
