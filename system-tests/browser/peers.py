"""The test relay and PKARR server, and the native CLI peer the browser calls."""

from __future__ import annotations

import asyncio
import base64
import urllib.error
import urllib.request
from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

import zbase32
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from harness.process import CliProcess

PKARR_PUBLISH_TIMEOUT = 30.0


@dataclass(frozen=True)
class Discovery:
    """The Compose relay and PKARR server as both the browser and the CLI reach them."""

    host: str

    @property
    def relay_url(self) -> str:
        return f"http://{self.host}:3340"

    @property
    def pkarr_relay(self) -> str:
        return f"http://{self.host}:8080/pkarr"

    def connect_sources(self) -> list[str]:
        """Origins the page must be allowed to reach: the relay's WebSocket and
        HTTP probe, and the PKARR server."""
        return [f"http://{self.host}:8080", f"http://{self.host}:3340", f"ws://{self.host}:3340"]

    async def wait_for_pkarr_record(self, peer_id_hex: str) -> None:
        """Waits until a peer's address record is published, so a dial can resolve it."""
        key = zbase32.encode(bytes.fromhex(peer_id_hex))
        url = f"{self.pkarr_relay}/{key}"

        def status() -> int | None:
            try:
                with urllib.request.urlopen(url, timeout=2) as response:
                    return response.status
            except urllib.error.HTTPError as error:
                return error.code
            except urllib.error.URLError:
                return None

        loop = asyncio.get_running_loop()
        deadline = loop.time() + PKARR_PUBLISH_TIMEOUT
        while await asyncio.to_thread(status) != 200:
            if loop.time() > deadline:
                raise AssertionError(f"PKARR record for {peer_id_hex} was not published: {url}")
            await asyncio.sleep(0.25)


@dataclass
class NativePeer:
    """A telepathy-cli process with its own identity."""

    name: str
    process: CliProcess
    peer_id: str
    secret_key: str

    async def command(self, cmd: str, **args: Any) -> dict:
        response = await self.process.send({"cmd": cmd, "args": args})
        if response.get("ok") is False:
            raise AssertionError(f"{self.name}: {cmd} failed: {response}")
        return response

    async def event(self, predicate: Callable[[dict], bool], timeout: float = 60.0) -> dict:
        """The next event that matches; earlier events that do not are skipped."""
        return await self.process.expect_event(predicate, timeout=timeout)


def new_identity(
    sorts_before: str | None = None, *, sorts_after: str | None = None
) -> tuple[str, str]:
    """A fresh Ed25519 identity: the base64 secret key and the hex peer ID.

    The peer with the lower ID dials the other member of a room.
    """
    if sorts_before is not None and sorts_after is not None:
        raise ValueError("choose one direction for the dial")
    while True:
        key = Ed25519PrivateKey.generate()
        public = key.public_key().public_bytes(
            encoding=serialization.Encoding.Raw, format=serialization.PublicFormat.Raw
        )
        if sorts_before is not None and public.hex() >= sorts_before:
            continue
        if sorts_after is not None and public.hex() <= sorts_after:
            continue
        break
    secret = key.private_bytes(
        encoding=serialization.Encoding.Raw,
        format=serialization.PrivateFormat.Raw,
        encryption_algorithm=serialization.NoEncryption(),
    )
    return base64.b64encode(secret).decode("ascii"), public.hex()
