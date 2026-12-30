"""Sends commands to a CLI, and reads its answers and events."""

from __future__ import annotations

import asyncio
import json

from harness.process import CliProcess

_MANAGER_STATES = ("Stopped", "Starting", "Active", "Failed")


async def send_ok(
    actor: CliProcess,
    actor_name: str,
    command: dict,
    *,
    timeout: float = 20.0,
) -> dict:
    try:
        response = await asyncio.wait_for(actor.send(command), timeout=timeout)
    except asyncio.TimeoutError as exc:
        raise AssertionError(
            f"{actor_name} {command.get('cmd')} was not acked within {timeout:.1f}s"
        ) from exc
    assert response.get("ok") is True, f"{actor_name} {command.get('cmd')} failed: {response}"
    return response


def assert_ack_error_contains(response: dict, expected: str) -> None:
    assert response.get("ok") is False, f"expected failed ack, got {response}"
    error = response.get("error")
    assert isinstance(error, str), f"expected string error in {response}"
    assert expected in error, f"expected {expected!r} in error {error!r}"


async def wait_for_message_since(
    actor: CliProcess,
    start_index: int,
    predicate,
    *,
    timeout: float,
    description: str,
) -> dict:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout
    while True:
        for message in actor.stdout_lines()[start_index:]:
            if predicate(message):
                return message
        if loop.time() >= deadline:
            recent = actor.stdout_lines()[start_index:][-40:]
            raise AssertionError(
                f"{description}: not observed within {timeout:.1f}s; "
                f"messages since baseline (last 40): {json.dumps(recent)}"
            )
        await asyncio.sleep(0.05)


async def wait_for_stderr_since(
    actor: CliProcess, start_index: int, needle: str, *, timeout: float
) -> bool:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout
    while loop.time() < deadline:
        if any(needle in line for line in actor.stderr_lines()[start_index:]):
            return True
        await asyncio.sleep(0.001)
    return False


def manager_state_from_event(message: dict) -> str | None:
    if message.get("kind") != "event" or message.get("type") != "manager_active":
        return None

    matched = [state for state in _MANAGER_STATES if state in message]
    if len(matched) != 1:
        return None
    return matched[0]


async def wait_for_relay_ready(actor: CliProcess, timeout: float = 30.0) -> dict:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout
    while loop.time() < deadline:
        for message in actor.stdout_lines():
            if manager_state_from_event(message) == "Active":
                return message
        await asyncio.sleep(0.05)

    transcript = "\n".join(str(message) for message in actor.stdout_lines())
    stderr = "\n".join(actor.stderr_lines())
    raise AssertionError(
        "manager_active Active event not observed within timeout.\n"
        f"Captured stdout transcript:\n{transcript}\n"
        f"Captured stderr:\n{stderr}"
    )


def name_of_status(status: object) -> str | None:
    if isinstance(status, str):
        return status
    if isinstance(status, dict) and len(status) == 1:
        only_key = next(iter(status.keys()))
        if isinstance(only_key, str):
            return only_key
    return None


def is_session_status(message: dict, peer: str | None, status_name: str) -> bool:
    return (
        message.get("kind") == "event"
        and message.get("type") == "session_status"
        and message.get("peer") == peer
        and name_of_status(message.get("status")) == status_name
    )


def latest_session_statuses(messages: list[dict]) -> dict[str, str]:
    statuses: dict[str, str] = {}
    for message in messages:
        if message.get("kind") != "event" or message.get("type") != "session_status":
            continue
        peer = message.get("peer")
        if not isinstance(peer, str):
            continue
        status_name = name_of_status(message.get("status"))
        if status_name:
            statuses[peer] = status_name
    return statuses


def call_state_name(state: object) -> str | None:
    if isinstance(state, str):
        return state
    if isinstance(state, dict) and len(state) == 1:
        only_key = next(iter(state.keys()))
        if isinstance(only_key, str):
            return only_key
    return None


def is_call_state(event: dict, state_name: str) -> bool:
    if event.get("type") != "call_state":
        return False
    return call_state_name(event.get("state")) == state_name


def room_peer_from_state(message: dict, state_name: str) -> str | None:
    if message.get("kind") != "event" or message.get("type") != "call_state":
        return None
    state = message.get("state")
    if isinstance(state, dict) and state.get(state_name) is not None:
        peer = state.get(state_name)
        if isinstance(peer, str):
            return peer
    return None


def error_events(messages: list[dict]) -> list[dict]:
    return [
        message
        for message in messages
        if message.get("kind") == "event" and message.get("type") in {"error", "Error"}
    ]


def has_error_event(messages: list[dict]) -> bool:
    for message in messages:
        if message.get("kind") != "event":
            continue
        if message.get("type") in {"Error", "error"}:
            return True
    return False
