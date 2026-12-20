"""Process lifecycle regressions for the NDJSON harness."""

import asyncio
import base64
import errno
import os
import signal
import subprocess
import sys
import textwrap
import threading
from pathlib import Path

import pytest

from harness.process import (
    CliProcess,
    kill_leftover_cli_processes,
    start_all,
    terminate_all,
)
from harness.scenario import ScenarioRunner

SYSTEM_TEST_ROOT = Path(__file__).resolve().parents[1]
# A live contact peer id cannot be predicted, so the failing setup step uses a
# malformed one, which the CLI rejects with "Invalid contact format".
MALFORMED_PEER_ID = "zz-not-hex-🎧"


def _is_running(pid: int) -> bool:
    """True while pid is a live (not zombie) process."""
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
    except FileNotFoundError:
        return False
    state = stat.rsplit(")", 1)[1].split()[0]
    return state not in {"Z", "X"}


async def _wait_until_gone(pid: int, timeout: float) -> bool:
    deadline = asyncio.get_running_loop().time() + timeout
    while _is_running(pid):
        if asyncio.get_running_loop().time() >= deadline:
            return False
        await asyncio.sleep(0.05)
    return True


class UnspawnableCli(CliProcess):
    """Fails to start the way fork fails at the container's task cap."""

    async def start(self) -> None:
        raise BlockingIOError(errno.EAGAIN, "Resource temporarily unavailable")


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
        stdin = cli._stdin
        assert proc is not None and stdin is not None
        stdin.write(b'{"id":"shutdown-with-stdout-buffered","cmd":"shutdown"}\n')
        stdin.close()
        await stdin.wait_closed()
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


async def test_failed_group_setup_leaves_no_cli_running(binaries: dict[str, str]) -> None:
    """A setup step failing after the group started must stop every CLI.

    This is the room fixtures' shape: start the group, bring each actor online,
    and on any failure stop what was started. Before, a failure after the spawn
    (EAGAIN in a helper thread) left the fixture without its actors and the
    CLIs ran on after the test, for hours.
    """
    actors = [CliProcess(binaries["cli"], None, 0, ["127.0.0.1"]) for _ in range(3)]
    with pytest.raises(AssertionError, match="Invalid contact format"):
        try:
            await start_all(actors)
            for actor in actors:
                await actor.expect_event(lambda event: event.get("type") == "ready", 10)
            ack = await actors[1].send(
                {
                    "cmd": "add_contact",
                    "args": {"id": "bob", "nickname": "Bob 🎧", "peer_id": MALFORMED_PEER_ID},
                }
            )
            assert ack.get("ok") is True, f"add_contact failed: {ack.get('error')}"
        finally:
            await terminate_all(actors)

    pids = [actor.pid for actor in actors]
    assert None not in pids, f"setup failed before every CLI started: {pids}"
    survivors = [pid for pid in pids if _is_running(pid)]
    assert not survivors, f"CLIs from the failed setup are still running: {survivors}"
    assert kill_leftover_cli_processes() == []


async def test_failed_start_stops_the_clis_that_did_start(binaries: dict[str, str]) -> None:
    """One CLI failing to spawn must not leave its siblings running.

    start_all lets every start finish before raising, so the cleanup sees each
    CLI that did start; with a bare gather, siblings still spawning when the
    error propagated started after the cleanup and were never stopped.
    """
    actors = [
        CliProcess(binaries["cli"], None, 0, ["127.0.0.1"]),
        UnspawnableCli(binaries["cli"], None, 0, ["127.0.0.1"]),
        CliProcess(binaries["cli"], None, 0, ["127.0.0.1"]),
    ]
    with pytest.raises(BlockingIOError):
        try:
            await start_all(actors)
        finally:
            await terminate_all(actors)

    started = [actors[0].pid, actors[2].pid]
    assert None not in started, "start_all raised before every other CLI had started"
    survivors = [pid for pid in started if pid is not None and _is_running(pid)]
    assert not survivors, f"CLIs started next to the failed one are still running: {survivors}"


async def test_leftover_cli_is_killed(binaries: dict[str, str]) -> None:
    """The per-test safety net kills a CLI whose owner never stopped it."""
    forgotten = CliProcess(binaries["cli"], None, 0, ["127.0.0.1"])
    await forgotten.start()
    await forgotten.expect_event(lambda event: event.get("type") == "ready", 10)
    pid = forgotten.pid
    assert pid is not None and _is_running(pid)

    assert kill_leftover_cli_processes() == [pid]
    assert not _is_running(pid), f"leftover CLI {pid} survived SIGKILL"
    assert kill_leftover_cli_processes() == []
    # Stopping it afterwards, as a late fixture teardown would, is harmless.
    await forgotten.terminate()


async def test_cli_dies_with_the_process_that_started_it(binaries: dict[str, str]) -> None:
    """A pytest worker that is killed outright cannot orphan its CLIs.

    An idle CLI also exits at stdin EOF, so the worker hands a copy of the
    CLI's stdin to a helper that outlives it: only the parent-death signal
    can stop the CLI then, as with a CLI stuck in shutdown.
    """
    script = textwrap.dedent(
        """
        import asyncio, subprocess, sys
        sys.path.insert(0, sys.argv[1])
        from harness.process import CliProcess

        async def main():
            cli = CliProcess(sys.argv[2], None, 0, ["127.0.0.1"])
            await cli.start()
            await cli.expect_event(lambda event: event.get("type") == "ready", 10)
            stdin_fd = cli._stdin.transport.get_extra_info("pipe").fileno()
            holder = subprocess.Popen(["sleep", "120"], pass_fds=[stdin_fd])
            print(cli.pid, holder.pid, flush=True)
            await asyncio.Event().wait()

        asyncio.run(main())
        """
    )
    worker = subprocess.Popen(
        [sys.executable, "-c", script, str(SYSTEM_TEST_ROOT), binaries["cli"]],
        stdout=subprocess.PIPE,
        text=True,
    )
    holder_pid: int | None = None
    try:
        assert worker.stdout is not None
        line = await asyncio.wait_for(asyncio.to_thread(worker.stdout.readline), 15)
        cli_pid, holder_pid = (int(pid) for pid in line.split())
        assert _is_running(cli_pid)
    finally:
        worker.send_signal(signal.SIGKILL)
        worker.wait()
    try:
        if not await _wait_until_gone(cli_pid, 5):
            os.kill(cli_pid, signal.SIGKILL)
            pytest.fail(f"CLI {cli_pid} outlived the killed process that started it")
    finally:
        if holder_pid is not None:
            os.kill(holder_pid, signal.SIGKILL)


def _running_children(name: str) -> list[int]:
    children = []
    for stat_path in Path("/proc").glob("[0-9]*/stat"):
        try:
            stat = stat_path.read_text()
        except OSError:
            continue
        comm = stat[stat.index("(") + 1 : stat.rindex(")")]
        state, ppid = stat.rsplit(")", 1)[1].split()[:2]
        if int(ppid) == os.getpid() and comm == name and state not in {"Z", "X"}:
            children.append(int(stat_path.parent.name))
    return children


def test_loop_close_during_cli_start_finishes_and_kills_the_cli(
    binaries: dict[str, str],
) -> None:
    """A CLI start still spawning when its event loop closes must not hang it.

    pytest-asyncio closes each loop by cancelling every pending task and
    waiting for all of them, outside pytest-timeout. A start cancelled there
    while asyncio was still connecting the child's pipes never finished, which
    hung a pytest worker after its last test until the run was interrupted.
    """
    cli = CliProcess(binaries["cli"], None, 0, ["127.0.0.1"])
    runner = asyncio.Runner()
    starts: list[asyncio.Task[None]] = []

    async def leave_start_spawning() -> None:
        starts.append(asyncio.create_task(cli.start()))
        await asyncio.sleep(0)

    runner.run(leave_start_spawning())
    assert not starts[0].done(), "the start finished before the loop closed"
    closer = threading.Thread(target=runner.close, daemon=True)
    closer.start()
    closer.join(10)
    assert not closer.is_alive(), "closing the loop hung on a CLI start it cancelled"
    survivors = _running_children("telepathy-cli") + _running_children("setpriv")
    assert not survivors, f"the cancelled start left CLIs running: {survivors}"
    assert kill_leftover_cli_processes() == []


# How long a correct CLI needs to answer one command, or to exit after shutdown.
COMMAND_BOUND_SECONDS = 10.0
# The malformed command is rejected locally; a correct CLI answers at once.
REPLY_BOUND_SECONDS = 5.0


async def _start_host_cli(
    binaries: dict[str, str], *, wait_for_ready: bool = True
) -> CliProcess:
    """A CLI on the host with an ephemeral port: no network namespace is needed."""
    cli = CliProcess(
        binary_path=binaries["cli"],
        namespace=None,
        listen_port=0,
        bind_addresses=["127.0.0.1"],
    )
    await cli.start()
    if wait_for_ready:
        try:
            await cli.expect_event(
                lambda event: event.get("type") == "ready", timeout=COMMAND_BOUND_SECONDS
            )
        except BaseException:
            await cli.terminate()
            raise
    return cli


@pytest.mark.asyncio
async def test_race_audit_command_unanswered_when_cli_exits_settles(
    binaries: dict[str, str],
) -> None:
    """sys-1: a command the CLI exits without answering must settle its sender."""
    cli = await _start_host_cli(binaries)
    try:
        # The command loop breaks on shutdown and the dispatcher is aborted
        # with whatever is still queued, so `list_devices` is never answered.
        # This stands in for any CLI that exits with a command outstanding,
        # such as a crash during fixture setup.
        shutdown = asyncio.create_task(cli.send({"cmd": "shutdown"}))
        queued = asyncio.create_task(cli.send({"cmd": "list_devices"}))
        done, pending = await asyncio.wait(
            {shutdown, queued}, timeout=COMMAND_BOUND_SECONDS
        )
        exit_code = await cli.wait_exit(COMMAND_BOUND_SECONDS)
        assert shutdown in done and queued not in pending, (
            "BUG sys-1: the CLI exited with a command unanswered and left the sender of "
            "that command pending forever; a test that awaits send() directly hangs until "
            f"the job timeout instead of failing with the exit (exit code {exit_code})"
        )
    finally:
        await cli.terminate()


@pytest.mark.asyncio
async def test_race_audit_scenario_malformed_command_is_answered_by_id(
    binaries: dict[str, str],
) -> None:
    """cli-2-1 through the scenario runner: the step must get a failed ack."""
    # The scenario itself waits for `ready`, so leave that event in the queue.
    cli = await _start_host_cli(binaries, wait_for_ready=False)
    try:
        runner = ScenarioRunner()
        scenario = runner.load(
            SYSTEM_TEST_ROOT / "scenarios" / "cli_malformed_command_answered.yaml"
        )
        try:
            await runner.run(scenario, {"alice": cli}, initial_variables={})
        except AssertionError as error:
            pytest.fail(
                "BUG cli-2-1: the scenario step for a malformed command timed out waiting "
                f"for its reply, because the CLI answers with an error event whose id is "
                f"null and never acks the request: {error}",
                pytrace=False,
            )
    finally:
        await cli.terminate()


@pytest.mark.asyncio
async def test_race_audit_events_emitted_before_exit_stay_observable(
    binaries: dict[str, str],
) -> None:
    """sys-2-1: `expect_event` must not fail on exit while stdout is undrained."""
    cli = await _start_host_cli(binaries)
    try:
        # Bring a manager up so shutdown has a `Stopped` state to emit: it is
        # written before the shutdown ack and before the process exits.
        key = base64.b64encode(os.urandom(32)).decode("ascii")
        await cli.send({"cmd": "set_identity", "args": {"key_b64": key}})
        await cli.send({"cmd": "start_manager"})
        await cli.expect_event(
            lambda event: event.get("type") == "manager_active" and "Starting" in event,
            timeout=COMMAND_BOUND_SECONDS,
        )
        await cli.send({"cmd": "shutdown"})
        exit_code = await cli.wait_exit(COMMAND_BOUND_SECONDS)

        stopped = None
        reason = ""
        try:
            stopped = await cli.expect_event(
                lambda event: event.get("type") == "manager_active"
                and "Stopped" in event,
                timeout=COMMAND_BOUND_SECONDS,
            )
        except RuntimeError as error:
            reason = str(error)
        assert stopped is not None, (
            "BUG sys-2-1: expect_event raised as soon as the exit code was reaped "
            f"({reason}); the manager_active(Stopped) event the CLI wrote before exiting "
            f"could not be observed (exit code {exit_code})"
        )
    finally:
        await cli.terminate()


@pytest.mark.asyncio
async def test_race_audit_duplicate_request_id_settles_both_senders(
    binaries: dict[str, str],
) -> None:
    """sys-2-2: a second command reusing an in-flight request id must not orphan the first."""
    cli = await _start_host_cli(binaries)
    try:
        senders = [
            asyncio.ensure_future(cli.send({"id": "dup-1", "cmd": "list_devices"}))
            for _ in range(2)
        ]
        done, pending = await asyncio.wait(senders, timeout=REPLY_BOUND_SECONDS)
        outcomes = [_settled_outcome(task) for task in senders]
        for task in pending:
            task.cancel()
        assert not pending, (
            "BUG sys-2-2: two commands sent with the same request id left the first sender "
            f"pending forever (settled={len(done)}/2); the second send() overwrote the "
            "pending future in CliProcess._pending, so a test awaiting it hangs until the "
            f"job timeout; outcomes={outcomes!r}"
        )
    finally:
        await cli.terminate()


def _settled_outcome(task: asyncio.Future) -> str:
    if not task.done():
        return "pending"
    if task.cancelled():
        return "cancelled"
    error = task.exception()
    return repr(error) if error is not None else "ok"
