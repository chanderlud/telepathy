"""Chat belongs to a call."""

from __future__ import annotations

import pytest

from harness.clients.scenarios import run_scenario
from harness.network_profiles import NETWORK_PROFILES
from harness.process import CliProcess
from harness.topology import NetworkProfile, TopologyManager

# Must match the in-call chat text in the chat_without_call_*.yaml scenarios.
IN_CALL_CHAT_TEXT = "In the call now — can you hear me? 🎧"


def _assert_only_in_call_chat_delivered(bob: CliProcess) -> None:
    received = [
        message.get("text")
        for message in bob.stdout_lines()
        if message.get("kind") == "event" and message.get("type") == "message_received"
    ]
    assert received == [IN_CALL_CHAT_TEXT], (
        "bob must receive only the chat sent inside the call; chat sent while no "
        "call was active must never be delivered into a later call "
        f"(protocol_transport-2). received={received}"
    )


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_chat_without_call_does_not_block(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """protocol_transport-1 (and -2): ten chats without a call are acked promptly."""
    _ = topology, profile
    await run_scenario("chat_without_call_does_not_block.yaml", cli_pair)
    _assert_only_in_call_chat_delivered(cli_pair["bob"])


@pytest.mark.asyncio
@pytest.mark.parametrize("profile", [NETWORK_PROFILES[0]], ids=lambda profile: profile.name)
async def test_chat_without_call_not_flushed_into_call(
    topology: TopologyManager,
    cli_pair: dict[str, CliProcess],
    profile: NetworkProfile,
) -> None:
    """protocol_transport-2: chat sent outside a call never shows up in a later call."""
    _ = topology, profile
    await run_scenario("chat_without_call_not_flushed_into_call.yaml", cli_pair)
    _assert_only_in_call_chat_delivered(cli_pair["bob"])
