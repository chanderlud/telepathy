"""Stops a manager or a CLI while one of its callbacks may be parked."""

from __future__ import annotations

import asyncio
from contextlib import suppress

from harness.clients.messages import manager_state_from_event, wait_for_message_since
from harness.clients.stalls import release_stall
from harness.process import CliProcess

# Longer than the 3 s that closing an endpoint can take, and shorter than the 15 s for
# which a ghost session would hold the teardown.
TEARDOWN_ACK_BOUND_SECONDS = 10.0

# How long the manager needs after Stopped to cancel its dials and drain its sessions.
# Aiming only: no assertion depends on it.
TEARDOWN_AIM_GRACE_SECONDS = 0.3


def start_teardown(actor: CliProcess, command: dict) -> asyncio.Task:
    return asyncio.create_task(actor.send(command))


async def expect_teardown_ack(
    task: asyncio.Task, actor_name: str, command: str, *, finding: str, situation: str
) -> None:
    try:
        response = await asyncio.wait_for(task, timeout=TEARDOWN_ACK_BOUND_SECONDS)
    except asyncio.TimeoutError as exc:
        raise AssertionError(
            f"{actor_name} {command} did not return within "
            f"{TEARDOWN_ACK_BOUND_SECONDS:.0f}s {situation} ({finding})"
        ) from exc
    assert response.get("ok") is True, f"{actor_name} {command} failed: {response}"


async def aim_after_manager_teardown(actor: CliProcess, start_index: int) -> bool:
    try:
        await wait_for_message_since(
            actor,
            start_index,
            lambda message: manager_state_from_event(message) == "Stopped",
            timeout=10.0,
            description="manager_active Stopped",
        )
    except AssertionError:
        return False
    await asyncio.sleep(TEARDOWN_AIM_GRACE_SECONDS)
    return True


async def release_stall_during_shutdown(
    actor: CliProcess, actor_name: str, kind: str, shutdown: asyncio.Task
) -> None:
    """Releases a parked callback while shutdown may still be running.

    Only a CLI that has acked its shutdown may leave the release unanswered.
    """
    if shutdown.done():
        return
    release = asyncio.create_task(release_stall(actor, actor_name, kind))
    await asyncio.wait({release, shutdown}, return_when=asyncio.FIRST_COMPLETED)
    if not release.done():
        release.cancel()
        with suppress(asyncio.CancelledError):
            await release
        return
    if release.exception() is not None and not shutdown.done():
        # The write or ack may have failed because the CLI is exiting after its
        # shutdown ack, which the harness may not have read yet.
        await asyncio.wait({shutdown}, timeout=TEARDOWN_ACK_BOUND_SECONDS)
    if not shutdown.done():
        release.result()


async def expect_clean_exit(actor: CliProcess, actor_name: str) -> None:
    try:
        exit_code = await actor.wait_exit(timeout=10.0)
    except asyncio.TimeoutError as exc:
        raise AssertionError(f"{actor_name} acked shutdown but did not exit within 10s") from exc
    assert exit_code == 0, f"{actor_name} exited with {exit_code} after shutdown"
