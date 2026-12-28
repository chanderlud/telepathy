"""What the harness does with a CLI, checked with a script in its place."""

from __future__ import annotations

import asyncio
import json
import shutil
import sys
from pathlib import Path

import pytest

from harness import process as harness_process
from harness.process import (
    CliProcess,
    _build_exec_args,
    kill_leftover_cli_processes,
    start_all,
    terminate_all,
)

FAKE_CLI = """#!{python}
import json, os, signal, sys, time

def say(value):
    # The signal handler says something too, and Python's own streams refuse to be
    # entered twice.
    if not isinstance(value, bytes):
        value = (value if isinstance(value, str) else json.dumps(value) + "\\n").encode()
    while value:
        value = value[os.write(1, value):]

with open({starts!r}, "a") as starts:
    starts.write(json.dumps({{"pid": os.getpid(), "args": sys.argv[1:]}}) + "\\n")

def on_term(*_):
    say({{"kind": "event", "type": "stopping"}})
    os._exit(0)

signal.signal(signal.SIGTERM, on_term)
say({{"kind": "event", "type": "ready"}})
for line in sys.stdin:
    request = json.loads(line)
    command = request["cmd"]
    reply = {{"kind": "ack", "id": request["id"], "ok": True}}
    if command == "ignore_sigterm":
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
    elif command == "noise":
        say("not json zoë\\n\\n[1, 2]\\n")
        say(b"caf\\xe9\\n")
        sys.stderr.buffer.write(b"caf\\xe9\\n")
        say({{"kind": "event", "type": "statistics"}})
        say({{"kind": "greeting", "type": "call_state"}})
        say("x" * (1024 * 1024 + 10) + "\\n")
        sys.stderr.write("y" * (1024 * 1024 + 10) + "\\nafter the long line\\n")
        sys.stderr.flush()
        say({{"kind": "ack", "id": 7, "ok": True}})
        say({{"kind": "ack", "id": ["a", "list"], "ok": True}})
        say({{"kind": "ack", "id": "someone-else", "ok": True}})
    elif command == "exit":
        os._exit(request["args"]["code"])
    elif command == "close_stdout":
        os.close(1)
    elif command == "echo":
        reply = {{"kind": "result", "id": request["id"], "data": request}}
    say(reply)
# Keeps running after its input ends, as a CLI that hangs in its shutdown does.
while True:
    time.sleep(0.1)
"""


class Actor:
    def __init__(self, folder: Path, **options) -> None:
        self.starts_file = folder / "starts"
        binary = folder / "cli"
        binary.write_text(
            FAKE_CLI.format(python=sys.executable, starts=str(self.starts_file)), encoding="utf-8"
        )
        binary.chmod(0o755)
        self.cli = CliProcess(str(binary), None, 0, ["127.0.0.1"], **options)

    async def start(self) -> CliProcess:
        await self.cli.start()
        await self.ready()
        return self.cli

    async def ready(self) -> None:
        await self.cli.expect_event(lambda event: event["type"] == "ready", 10)

    def starts(self) -> list[dict]:
        return [json.loads(line) for line in self.starts_file.read_text().splitlines()]


@pytest.fixture
async def make_actor(tmp_path: Path):
    actors: list[Actor] = []

    def make(**options) -> Actor:
        folder = tmp_path / f"actor-{len(actors)}"
        folder.mkdir()
        actors.append(Actor(folder, **options))
        return actors[-1]

    yield make
    kill_leftover_cli_processes()


async def test_cli_gets_the_network_it_was_made_for(make_actor) -> None:
    plain = make_actor()
    await plain.start()
    full = make_actor(
        relay_url="http://100.64.0.1:3340",
        dns_endpoint="100.80.0.1:5300",
        dns_origin_domain="dns.iroh.test.",
        pkarr_relay="http://100.80.0.1:8080/pkarr",
        capture_audio_frame_indices=True,
    )
    full.cli.listen_port = 40142
    full.cli.bind_addresses = ["100.80.0.2", "::1"]
    await full.start()

    assert plain.starts()[0]["args"] == [
        "--listen-port", "0", "--bind-address", "127.0.0.1", "--system-test-audio",
    ]  # fmt: skip
    assert full.starts()[0]["args"] == [
        "--listen-port", "40142", "--bind-address", "100.80.0.2", "--bind-address", "::1",
        "--relay-url", "http://100.64.0.1:3340", "--dns-endpoint", "100.80.0.1:5300",
        "--dns-origin-domain", "dns.iroh.test.",
        "--pkarr-relay", "http://100.80.0.1:8080/pkarr",
        "--system-test-audio", "--capture-audio-frame-indices",
    ]  # fmt: skip


def test_cli_of_a_namespace_runs_inside_it_and_dies_with_its_parent(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr(shutil, "which", lambda name: f"/usr/bin/{name}")
    assert _build_exec_args("ns-gw3-cli-0", "/bin/cli", ["--flag"]) == [
        "/usr/bin/setpriv", "--pdeathsig", "KILL",
        "ip", "netns", "exec", "ns-gw3-cli-0", "/bin/cli", "--flag",
    ]  # fmt: skip
    monkeypatch.setattr(shutil, "which", lambda name: None)
    assert _build_exec_args(None, "/bin/cli", []) == ["/bin/cli"]


async def test_terminate_lets_the_cli_stop_by_itself(make_actor) -> None:
    actor = make_actor()
    cli = await actor.start()
    pid = cli.pid

    await cli.terminate()

    assert pid == actor.starts()[0]["pid"]
    assert not cli.is_running()
    assert cli.stdout_lines()[-1] == {"kind": "event", "type": "stopping"}
    assert cli._proc.returncode == 0
    assert kill_leftover_cli_processes() == []
    # A second stop, and one of a CLI that never started, have nothing to do.
    await cli.terminate()
    await make_actor().cli.terminate()
    await make_actor().cli.crash()


async def test_terminate_kills_a_cli_that_ignores_sigterm(make_actor) -> None:
    cli = await make_actor().start()
    await cli.send({"cmd": "ignore_sigterm"})
    loop = asyncio.get_running_loop()

    started = loop.time()
    await cli.terminate()

    assert cli._proc.returncode == -9
    assert 4.5 < loop.time() - started < 15
    assert kill_leftover_cli_processes() == []


async def test_cancelled_terminate_still_leaves_no_cli_running(make_actor) -> None:
    """A teardown that runs into its timeout is cancelled while it waits for the CLI."""
    cli = await make_actor().start()
    await cli.send({"cmd": "ignore_sigterm"})

    stop = asyncio.create_task(cli.terminate())
    await asyncio.sleep(0.3)
    stop.cancel()
    with pytest.raises(asyncio.CancelledError):
        await stop

    assert not cli.is_running()
    assert kill_leftover_cli_processes() == []


async def test_cli_that_closes_its_output_and_runs_on_is_reported_and_stopped(make_actor) -> None:
    cli = await make_actor().start()

    # It has no exit code to report.
    with pytest.raises(RuntimeError, match=r"CLI stdout closed$"):
        await cli.send({"cmd": "close_stdout"})
    with pytest.raises(RuntimeError, match=r"CLI stdout closed$"):
        await cli.send({"cmd": "echo"})
    assert cli.is_running()

    await cli.terminate()
    assert not cli.is_running()


async def test_crash_gives_the_cli_no_chance_to_stop(make_actor) -> None:
    cli = await make_actor().start()

    await cli.crash()

    assert cli._proc.returncode == -9
    assert not cli.is_running()
    assert cli.stdout_lines() == [{"kind": "event", "type": "ready"}]
    assert kill_leftover_cli_processes() == []
    with pytest.raises(RuntimeError, match=r"stdout closed \(exit code -9\)"):
        await cli.send({"cmd": "echo"})
    await cli.crash()


async def test_restarted_cli_starts_with_a_clean_record(make_actor) -> None:
    actor = make_actor()
    cli = await actor.start()
    cli.identity_peer_id = "a" * 64
    await cli.send({"id": "before", "cmd": "noise"})

    await cli.restart()
    assert cli.identity_peer_id is None
    await actor.ready()
    reply = await cli.send({"id": "after", "cmd": "echo"})

    first, second = actor.starts()
    assert not Path(f"/proc/{first['pid']}").exists(), "the old CLI still runs"
    assert first["pid"] != second["pid"] == cli.pid
    assert first["args"] == second["args"]
    assert reply["id"] == "after"
    assert cli.stdout_lines() == [{"kind": "event", "type": "ready"}, reply]
    assert cli.stderr_lines() == []


async def test_output_that_is_no_reply_does_not_stop_the_reader(make_actor) -> None:
    cli = await make_actor().start()

    reply = await cli.send({"id": "noise-1", "cmd": "noise"})
    async with asyncio.timeout(10):
        while "after the long line" not in cli.stderr_lines():
            await asyncio.sleep(0.02)

    assert reply == {"kind": "ack", "id": "noise-1", "ok": True}
    noted = cli.stderr_lines()
    assert "invalid stdout json: not json zoë" in noted
    assert "invalid stdout json: caf\ufffd" in noted
    assert "caf\ufffd" in noted
    assert "stdout JSON is not an object: [1, 2]" in noted
    assert any(line.startswith("stdout line exceeded stream limit") for line in noted)
    assert any(line.startswith("stderr line exceeded stream limit") for line in noted)
    assert "invalid stdout json: " not in noted, "an empty line was taken for output"
    # Replies that nobody asked for are still part of the record.
    assert [line["id"] for line in cli.stdout_lines() if line["kind"] == "ack"] == [
        7, ["a", "list"], "someone-else", "noise-1",
    ]  # fmt: skip
    # Only events reach those who wait for one.
    assert (await cli.expect_event(lambda event: True, 5))["type"] == "statistics"
    with pytest.raises(TimeoutError):
        await cli.expect_event(lambda event: True, 0.1)


async def test_exit_status_and_the_lines_before_it_are_reported(make_actor) -> None:
    cli = await make_actor().start()

    with pytest.raises(RuntimeError, match="stdout closed"):
        await cli.send({"cmd": "exit", "args": {"code": 7}})
    assert await cli.wait_exit(5) == 7
    assert kill_leftover_cli_processes() == []
    for _ in range(2):
        with pytest.raises(RuntimeError, match=r"stdout closed \(exit code 7\)"):
            await cli.expect_event(lambda event: True, 5)

    running = await make_actor().start()
    with pytest.raises(TimeoutError):
        await running.wait_exit(0.2)
    assert running.is_running()
    # The timeout left the CLI usable.
    assert (await running.send({"cmd": "echo"}))["kind"] == "result"


async def test_command_needs_a_running_cli_and_a_name(make_actor) -> None:
    unstarted = make_actor().cli
    assert unstarted.pid is None and not unstarted.is_running() and not unstarted.kill_now()
    with pytest.raises(RuntimeError, match="not started"):
        await unstarted.send({"cmd": "echo"})
    with pytest.raises(RuntimeError, match="not started"):
        await unstarted.wait_exit(1)

    cli = await make_actor().start()
    with pytest.raises(ValueError, match="requires 'cmd'"):
        await cli.send({"id": "nameless"})
    first, second = [await cli.send({"cmd": "echo"}) for _ in range(2)]
    assert first["id"] != second["id"], "the harness gave two commands one id"
    assert first["data"]["args"] == {}


async def test_expect_event_skips_other_events_and_gives_up_in_time(make_actor) -> None:
    cli = await make_actor().start()

    with pytest.raises(TimeoutError):
        await cli.expect_event(lambda event: event["type"] == "call_state", 0.2)
    cli._events.put_nowait({"type": "statistics"})
    cli._events.put_nowait({"type": "call_state", "state": "Connected"})

    event = await cli.expect_event(lambda event: event["type"] == "call_state", 5)
    assert event["state"] == "Connected"


async def test_failed_start_leaves_no_descriptor_and_no_cli(
    make_actor, monkeypatch: pytest.MonkeyPatch
) -> None:
    def descriptors() -> set[str]:
        return {path.name for path in Path("/proc/self/fd").iterdir()}

    warm_up = await make_actor().start()
    await warm_up.terminate()
    await asyncio.sleep(0)
    before = descriptors()

    missing = make_actor().cli
    missing.binary_path = "/no/such/telepathy-cli"
    monkeypatch.setattr(harness_process, "_build_exec_args", lambda _, binary, args: [binary, *args])
    with pytest.raises(FileNotFoundError):
        await missing.start()

    async def refuse_pipes(self, *descriptors: int) -> None:
        for descriptor in descriptors:
            harness_process.os.close(descriptor)
        raise OSError("too many open files")

    unconnected = make_actor()
    monkeypatch.setattr(CliProcess, "_connect_pipes", refuse_pipes)
    with pytest.raises(OSError, match="too many open files"):
        await unconnected.cli.start()

    assert not unconnected.cli.is_running()
    assert kill_leftover_cli_processes() == []
    await asyncio.sleep(0.1)
    assert descriptors() <= before

async def test_group_that_fails_to_start_or_stop_is_reported_and_handled_in_full(make_actor) -> None:
    class Stubborn(CliProcess):
        async def terminate(self) -> None:
            raise OSError("cannot stop")

    class Unstartable(CliProcess):
        async def start(self) -> None:
            raise OSError("cannot start")

    slow, stubborn, unstartable = (make_actor().cli for _ in range(3))
    stubborn.__class__ = Stubborn
    unstartable.__class__ = Unstartable

    with pytest.raises(OSError, match="cannot start"):
        await start_all([unstartable, slow, stubborn])
    assert slow.is_running() and stubborn.is_running()
    # It can stop by itself from here on.
    await slow.expect_event(lambda event: event["type"] == "ready", 10)

    with pytest.raises(OSError, match="cannot stop"):
        await terminate_all([stubborn, slow])
    assert not slow.is_running() and not stubborn.is_running()
    assert slow._proc.returncode == 0, "the failure of one kept another from stopping"
    assert kill_leftover_cli_processes() == []
