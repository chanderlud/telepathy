"""Gives a CLI an identity and waits until others can look it up."""

from __future__ import annotations

import asyncio
import base64
import urllib.request
from dataclasses import dataclass

import zbase32
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from harness.process import CliProcess
from harness.topology import TopologyManager


@dataclass(frozen=True)
class Identity:
    secret_key_b64: str
    peer_id_hex: str


def generate_identity() -> Identity:
    private_key = Ed25519PrivateKey.generate()
    secret_key = private_key.private_bytes(
        encoding=serialization.Encoding.Raw,
        format=serialization.PrivateFormat.Raw,
        encryption_algorithm=serialization.NoEncryption(),
    )
    public_key = private_key.public_key().public_bytes(
        encoding=serialization.Encoding.Raw,
        format=serialization.PublicFormat.Raw,
    )
    return Identity(
        secret_key_b64=base64.b64encode(secret_key).decode("ascii"),
        peer_id_hex=public_key.hex(),
    )


async def _set_identity(actor: CliProcess, identity: Identity) -> str:
    response = await actor.send(
        {
            "cmd": "set_identity",
            "args": {"key_b64": identity.secret_key_b64},
        }
    )
    if not response.get("ok"):
        raise AssertionError(f"set_identity failed: {response}")
    return identity.peer_id_hex


async def set_identity_on_actor(actor: CliProcess, identity: Identity) -> str:
    peer_id = await _set_identity(actor, identity)
    actor.identity = identity
    actor.identity_peer_id = peer_id
    return peer_id


def peer_id_to_z32(peer_id_hex: str) -> str:
    encode = getattr(zbase32, "encode")
    return encode(bytes.fromhex(peer_id_hex))


def _pkarr_record_url(relay_base: str, peer_id_hex: str) -> str:
    z32_key = peer_id_to_z32(peer_id_hex)
    return f"{relay_base.rstrip('/')}/{z32_key}"


async def _fetch_http_status(url: str) -> int | None:
    def _fetch() -> int | None:
        try:
            with urllib.request.urlopen(url, timeout=2) as response:
                return response.status
        except urllib.error.HTTPError as error:
            return error.code
        except urllib.error.URLError:
            return None

    return await asyncio.to_thread(_fetch)


async def wait_for_pkarr_published(
    peers: list[tuple[CliProcess, str]],
    topology: TopologyManager,
    timeout: float = 15.0,
) -> None:
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout

    pending: dict[str, tuple[str, str]] = {}
    for actor, namespace in peers:
        peer_id = actor.identity_peer_id
        if not isinstance(peer_id, str):
            raise AssertionError("cli process missing identity_peer_id before pkarr wait")
        relay_base = topology.pkarr_relay
        url = _pkarr_record_url(relay_base, peer_id)
        pending[url] = (namespace, peer_id)

    while loop.time() < deadline and pending:
        for url in list(pending.keys()):
            status = await _fetch_http_status(url)
            if status == 200:
                del pending[url]
        if pending:
            await asyncio.sleep(0.5)

    if not pending:
        return

    details = "\n".join(
        f"  namespace={namespace} peer_id={peer_id} url={url}"
        for url, (namespace, peer_id) in pending.items()
    )
    raise AssertionError(
        f"pkarr records not published within {timeout}s timeout:\n{details}"
    )
