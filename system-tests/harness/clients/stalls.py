"""Parks a callback of the CLI's frontend until the test releases it."""

from __future__ import annotations

from harness.clients.messages import send_ok, wait_for_message_since
from harness.process import CliProcess


def is_callback_stalled(message: dict, kind: str, contact_id: str | None = None) -> bool:
    return (
        message.get("kind") == "event"
        and message.get("type") == "callback_stalled"
        and message.get("callback") == kind
        and (contact_id is None or message.get("contact_id") == contact_id)
    )


async def arm_stall(
    actor: CliProcess, actor_name: str, kind: str, contact_id: str | None = None
) -> None:
    args: dict = {"kind": kind}
    if contact_id is not None:
        args["contact_id"] = contact_id
    await send_ok(actor, actor_name, {"cmd": "stall_callback", "args": args}, timeout=5.0)


async def release_stall(actor: CliProcess, actor_name: str, kind: str) -> None:
    # Answered by the CLI's dispatcher even while a teardown command blocks.
    await send_ok(
        actor, actor_name, {"cmd": "release_callback", "args": {"kind": kind}}, timeout=5.0
    )


async def wait_for_stall(
    actor: CliProcess,
    start_index: int,
    kind: str,
    contact_id: str | None = None,
    *,
    timeout: float = 30.0,
) -> dict:
    return await wait_for_message_since(
        actor,
        start_index,
        lambda message: is_callback_stalled(message, kind, contact_id),
        timeout=timeout,
        description=f"{kind} callback parked on the stall",
    )
