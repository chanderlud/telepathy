"""Process lifecycle regressions for the NDJSON harness."""

import asyncio

import pytest

from harness.process import CliProcess


class DelayedStdoutCli(CliProcess):
    """Run the real CLI with the stdout reader scheduled behind the test."""

    def __init__(self, binary_path: str) -> None:
        super().__init__(binary_path, None, 0, ["127.0.0.1"])
        self.resume_stdout = asyncio.Event()

    async def _drain_stdout(self) -> None:
        await self.resume_stdout.wait()
        await super()._drain_stdout()


async def test_terminate_keeps_trailing_stdout(binaries: dict[str, str]) -> None:
    cli = DelayedStdoutCli(binaries["cli"])
    await cli.start()
    try:
        # Reap the real child with its final reply still buffered. Use the
        # pipe directly because send() and wait_exit() depend on the reader.
        proc = cli._proc
        assert proc is not None and proc.stdin is not None
        proc.stdin.write(b'{"id":"shutdown-with-stdout-buffered","cmd":"shutdown"}\n')
        proc.stdin.close()
        await proc.stdin.wait_closed()
        assert await asyncio.wait_for(proc.wait(), 10) == 0

        termination = asyncio.create_task(cli.terminate())
        asyncio.get_running_loop().call_soon(cli.resume_stdout.set)
        await termination
        assert cli.stdout_lines()[-1:] == [
            {"kind": "ack", "id": "shutdown-with-stdout-buffered", "ok": True}
        ], "C22: terminate() discarded the buffered shutdown ack"
    finally:
        cli.resume_stdout.set()
        await cli.terminate()


async def test_cancelled_sender_frees_its_request_id(binaries: dict[str, str]) -> None:
    cli = DelayedStdoutCli(binaries["cli"])
    await cli.start()
    request = {"id": "device-list-after-cancellation", "cmd": "list_devices"}
    try:
        sender = asyncio.create_task(cli.send(request))
        # The send task writes its request before the cancellation runs. The
        # paused reader keeps the reply from settling the future first.
        asyncio.get_running_loop().call_soon(sender.cancel)
        with pytest.raises(asyncio.CancelledError):
            await sender

        cli.resume_stdout.set()
        # A subsequent result proves the abandoned reply has been drained.
        await asyncio.wait_for(cli.send({"cmd": "list_devices"}), 5)
        assert any(line.get("id") == request["id"] for line in cli.stdout_lines())
        reply = await asyncio.wait_for(cli.send(request), 5)
        assert reply["kind"] == "result" and reply["id"] == request["id"]
    finally:
        cli.resume_stdout.set()
        await cli.terminate()


async def test_pending_request_id_is_rejected(binaries: dict[str, str]) -> None:
    cli = DelayedStdoutCli(binaries["cli"])
    await cli.start()
    request = {"id": "device-list-in-flight", "cmd": "list_devices"}
    first = asyncio.create_task(cli.send(request))
    duplicate = asyncio.create_task(cli.send(request))
    try:
        with pytest.raises(ValueError, match=request["id"]):
            await asyncio.wait_for(duplicate, 5)

        cli.resume_stdout.set()
        reply = await asyncio.wait_for(first, 5)
        assert reply["kind"] == "result" and reply["id"] == request["id"]
        assert (await asyncio.wait_for(cli.send({"cmd": "shutdown"}), 5))["ok"]
        assert await cli.wait_exit(5) == 0
        assert sum(line.get("id") == request["id"] for line in cli.stdout_lines()) == 1
    finally:
        cli.resume_stdout.set()
        first.cancel()
        await asyncio.gather(first, return_exceptions=True)
        await cli.terminate()
