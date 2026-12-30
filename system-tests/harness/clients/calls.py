"""Calls between two CLIs, and the statistics they report."""

from __future__ import annotations

import asyncio

from harness.clients.messages import is_call_state, send_ok, wait_for_message_since
from harness.process import CliProcess


async def call_and_wait_connected_since(
    alice: CliProcess,
    bob: CliProcess,
    *,
    label: str,
) -> tuple[int, int]:
    """alice calls bob, bob accepts; returns the transcript indexes the call
    started at so callers can check what happened during this call."""
    alice_index = len(alice.stdout_lines())
    bob_index = len(bob.stdout_lines())
    await send_ok(alice, "alice", {"cmd": "start_call", "args": {"contact_id": "bob"}})
    prompt = await wait_for_message_since(
        bob,
        bob_index,
        lambda message: message.get("type") == "accept_call_prompt"
        and message.get("contact_id") == "alice",
        timeout=20.0,
        description=f"bob accept_call_prompt for {label}",
    )
    hint = (
        "a stale end_call permit from an earlier double hang-up must not end "
        "this call silently (call_negotiation-1)"
    )
    accept = await asyncio.wait_for(
        bob.send(
            {
                "cmd": "accept_call",
                "args": {"request_id": prompt.get("request_id"), "accept": True},
            }
        ),
        timeout=20.0,
    )
    assert accept.get("ok") is True, (
        f"bob could not accept {label}: the caller withdrew the offer before it "
        f"was answered; {hint}. ack={accept}"
    )
    await asyncio.gather(
        wait_for_message_since(
            alice,
            alice_index,
            lambda message: is_call_state(message, "Connected"),
            timeout=20.0,
            description=f"alice call_state Connected on {label}; {hint}",
        ),
        wait_for_message_since(
            bob,
            bob_index,
            lambda message: is_call_state(message, "Connected"),
            timeout=20.0,
            description=f"bob call_state Connected on {label}; {hint}",
        ),
    )
    return alice_index, bob_index


def _statistics_since(actor: CliProcess, start_index: int) -> list[dict]:
    return [
        message
        for message in actor.stdout_lines()[start_index:]
        if message.get("kind") == "event" and message.get("type") == "statistics"
    ]


def max_stat_value(stats: list[dict], field: str) -> float:
    values = [
        value
        for stat in stats
        if isinstance((value := stat.get(field)), (int, float))
    ]
    return float(max(values, default=0.0))


async def collect_statistics_window(
    actor: CliProcess,
    *,
    duration: float,
) -> list[dict]:
    start_index = len(actor.stdout_lines())
    await asyncio.sleep(duration)
    return _statistics_since(actor, start_index)
