"""Makes CLIs contacts of each other and connects them."""

from __future__ import annotations

import asyncio

from harness.clients.messages import is_session_status, send_ok, wait_for_message_since
from harness.process import CliProcess


async def add_contact(owner: CliProcess, contact_id: str, peer_id: str) -> None:
    response = await owner.send(
        {
            "cmd": "add_contact",
            "args": {"contact_id": contact_id, "peer_id": peer_id},
        }
    )
    assert response.get("ok") is True, f"add_contact {contact_id} failed: {response}"


async def add_all_contacts(actors: dict[str, CliProcess]) -> None:
    tasks = []
    for owner_name, owner in actors.items():
        for contact_name, contact in actors.items():
            if contact_name == owner_name:
                continue
            peer_id = contact.identity_peer_id
            if not isinstance(peer_id, str):
                raise AssertionError(f"{contact_name} missing identity_peer_id")
            tasks.append(add_contact(owner, contact_name, peer_id))
    await asyncio.gather(*tasks)


async def connect_pair_sessions(alice: CliProcess, bob: CliProcess) -> None:
    alice_peer_id = alice.identity_peer_id
    bob_peer_id = bob.identity_peer_id
    assert isinstance(alice_peer_id, str) and isinstance(bob_peer_id, str)
    await asyncio.gather(
        add_contact(alice, "bob", bob_peer_id),
        add_contact(bob, "alice", alice_peer_id),
    )
    alice_index = len(alice.stdout_lines())
    bob_index = len(bob.stdout_lines())
    await asyncio.gather(
        send_ok(alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}}),
        send_ok(bob, "bob", {"cmd": "start_session", "args": {"contact_id": "alice"}}),
    )
    await asyncio.gather(
        wait_for_message_since(
            alice,
            alice_index,
            lambda message: is_session_status(message, bob_peer_id, "Connected"),
            timeout=45.0,
            description="alice session to bob Connected",
        ),
        wait_for_message_since(
            bob,
            bob_index,
            lambda message: is_session_status(message, alice_peer_id, "Connected"),
            timeout=45.0,
            description="bob session to alice Connected",
        ),
    )


async def expect_fresh_session(
    alice: CliProcess, bob: CliProcess, alice_peer_id: str, bob_peer_id: str
) -> None:
    alice_index = len(alice.stdout_lines())
    bob_index = len(bob.stdout_lines())
    await send_ok(
        alice, "alice", {"cmd": "start_session", "args": {"contact_id": "bob"}}, timeout=30.0
    )
    await asyncio.gather(
        wait_for_message_since(
            alice,
            alice_index,
            lambda message: is_session_status(message, bob_peer_id, "Connected"),
            timeout=60.0,
            description="alice fresh session to bob Connected",
        ),
        wait_for_message_since(
            bob,
            bob_index,
            lambda message: is_session_status(message, alice_peer_id, "Connected"),
            timeout=60.0,
            description="bob fresh session to alice Connected",
        ),
    )
