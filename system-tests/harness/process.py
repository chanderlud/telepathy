from __future__ import annotations

import asyncio
import json
import os
import select
import shutil
import signal
import uuid
from contextlib import suppress
from typing import Callable, Iterable

_UNIT_COMMANDS = {
    "start_manager",
    "restart_manager",
    "shutdown",
    "end_call",
    "audio_test",
    "drain_audio_frame_indices",
    "list_devices",
}
_SUBPROCESS_STREAM_LIMIT = 1024 * 1024
# How long a CLI gets to exit after SIGKILL before cleanup reports it.
_KILL_WAIT_SECONDS = 5.0

# Every CLI this process started that has not been seen to exit, so a CLI that a
# fixture or test failed to stop can still be killed before the next test.
_RUNNING: set["CliProcess"] = set()


def _build_exec_args(
    namespace: str | None, binary: str, args: list[str]
) -> list[str]:
    # setpriv makes the kernel SIGKILL the CLI when the process that started it
    # dies, so a crashed or killed pytest worker cannot orphan its CLIs. The
    # signal survives the exec into ip netns exec and the CLI.
    setpriv = shutil.which("setpriv")
    prefix = [setpriv, "--pdeathsig", "KILL"] if setpriv else []
    if namespace:
        return [*prefix, "ip", "netns", "exec", namespace, binary, *args]
    return [*prefix, binary, *args]


def kill_leftover_cli_processes() -> list[int]:
    """SIGKILLs every CLI this process started that is still running.

    Returns the pids killed. Synchronous, so it works after the event loop that
    started the CLIs is closed.
    """
    killed = [cli.pid for cli in list(_RUNNING) if cli.kill_now()]
    return [pid for pid in killed if pid is not None]


async def start_all(processes: Iterable["CliProcess"]) -> None:
    """Starts every process, then raises the first start failure, if any.

    Every start runs to completion before an error propagates, so the caller's
    cleanup sees each process that did start; a plain gather would raise while
    other starts were still spawning.
    """
    results = await asyncio.gather(
        *(process.start() for process in processes), return_exceptions=True
    )
    for result in results:
        if isinstance(result, BaseException):
            raise result


async def terminate_all(processes: Iterable["CliProcess"]) -> None:
    """Terminates every process concurrently; one failing stop cannot leave
    the others running. Anything still alive afterwards is SIGKILLed, then the
    first stop error, if any, is raised."""
    processes = list(processes)
    results = await asyncio.gather(
        *(process.terminate() for process in processes), return_exceptions=True
    )
    for process in processes:
        process.kill_now()
    for result in results:
        if isinstance(result, BaseException):
            raise result


class CliProcess:
    def __init__(
        self,
        binary_path: str,
        namespace: str,
        listen_port: int,
        bind_addresses: list[str],
        relay_url: str | None = None,
        dns_endpoint: str | None = None,
        dns_origin_domain: str | None = None,
        pkarr_relay: str | None = None,
        capture_audio_frame_indices: bool = False,
    ) -> None:
        self.binary_path = binary_path
        self.namespace = namespace
        self.listen_port = listen_port
        self.bind_addresses = bind_addresses
        self.relay_url = relay_url
        self.dns_endpoint = dns_endpoint
        self.dns_origin_domain = dns_origin_domain
        self.pkarr_relay = pkarr_relay
        self.capture_audio_frame_indices = capture_audio_frame_indices

        self._proc: asyncio.subprocess.Process | None = None
        self._pidfd: int | None = None
        self._stdin: asyncio.StreamWriter | None = None
        self._stdout: asyncio.StreamReader | None = None
        self._stderr: asyncio.StreamReader | None = None
        self._stderr_task: asyncio.Task[None] | None = None
        self._stdout_task: asyncio.Task[None] | None = None
        self.identity_peer_id: str | None = None

        self._stderr_log: list[str] = []
        self._stdout_log: list[dict] = []
        self._pending: dict[str, asyncio.Future[dict]] = {}
        self._events: asyncio.Queue[dict | None] = asyncio.Queue()
        self._stdout_closed = False
        self.identity: object | None = None

    @property
    def pid(self) -> int | None:
        return self._proc.pid if self._proc is not None else None

    def is_running(self) -> bool:
        """Whether the started process has not exited yet (reaped or not)."""
        if self._pidfd is None:
            return False
        readable, _, _ = select.select([self._pidfd], [], [], 0)
        return not readable

    def kill_now(self) -> bool:
        """SIGKILLs the process if it is still running and waits for it to die.

        Returns whether it was running. Uses the pidfd taken at start, so a
        reused pid is never signalled.
        """
        if self._pidfd is None:
            return False
        was_running = self.is_running()
        if was_running:
            with suppress(ProcessLookupError):
                signal.pidfd_send_signal(self._pidfd, signal.SIGKILL)
            select.select([self._pidfd], [], [], _KILL_WAIT_SECONDS)
        self._forget()
        return was_running

    def _forget(self) -> None:
        _RUNNING.discard(self)
        if self._pidfd is not None:
            os.close(self._pidfd)
            self._pidfd = None

    async def start(self) -> None:
        args = ["--listen-port", str(self.listen_port)]
        for bind_address in self.bind_addresses:
            args.extend(["--bind-address", bind_address])
        if self.relay_url is not None:
            args.extend(["--relay-url", self.relay_url])
        if self.dns_endpoint is not None:
            args.extend(["--dns-endpoint", self.dns_endpoint])
        if self.dns_origin_domain is not None:
            args.extend(["--dns-origin-domain", self.dns_origin_domain])
        if self.pkarr_relay is not None:
            args.extend(["--pkarr-relay", self.pkarr_relay])
        args.append("--system-test-audio")
        if self.capture_audio_frame_indices:
            args.append("--capture-audio-frame-indices")
        exec_args = _build_exec_args(self.namespace, self.binary_path, args)
        # The harness makes the pipes itself. Given PIPE, CPython 3.12's
        # create_subprocess_exec cannot finish if it is cancelled while
        # connecting them: it kills the child, then waits forever for pipes
        # that never connected. pytest-asyncio's loop teardown cancels every
        # pending task and waits for all of them, outside pytest-timeout, so one
        # such spawn hung a whole worker. With plain descriptors asyncio has no
        # pipes to wait for.
        stdin_read, stdin_write = os.pipe()
        stdout_read, stdout_write = os.pipe()
        stderr_read, stderr_write = os.pipe()
        parent_ends = [stdin_write, stdout_read, stderr_read]
        try:
            self._proc = await asyncio.create_subprocess_exec(
                *exec_args, stdin=stdin_read, stdout=stdout_write, stderr=stderr_write
            )
        except BaseException:
            for fd in parent_ends:
                os.close(fd)
            raise
        finally:
            for fd in (stdin_read, stdout_write, stderr_write):
                os.close(fd)
        try:
            self._pidfd = os.pidfd_open(self._proc.pid)
        except ProcessLookupError:
            self._pidfd = None
        else:
            _RUNNING.add(self)
        try:
            await self._connect_pipes(*parent_ends)
        except BaseException:
            self.kill_now()
            raise
        self._stderr_task = asyncio.create_task(self._drain_stderr())
        self._stdout_task = asyncio.create_task(self._drain_stdout())

    async def _connect_pipes(self, stdin_fd: int, stdout_fd: int, stderr_fd: int) -> None:
        """Wraps the parent's pipe ends in streams; each transport owns its
        descriptor once connected, and unconnected ones are closed here."""
        loop = asyncio.get_running_loop()
        files = {
            "stdin": os.fdopen(stdin_fd, "wb", buffering=0),
            "stdout": os.fdopen(stdout_fd, "rb", buffering=0),
            "stderr": os.fdopen(stderr_fd, "rb", buffering=0),
        }
        try:
            for name in ("stdout", "stderr"):
                reader = asyncio.StreamReader(limit=_SUBPROCESS_STREAM_LIMIT)
                await loop.connect_read_pipe(
                    lambda reader=reader: asyncio.StreamReaderProtocol(reader), files[name]
                )
                setattr(self, f"_{name}", reader)
                del files[name]
            # StreamReaderProtocol gives the writer drain() and wait_closed().
            transport, protocol = await loop.connect_write_pipe(
                lambda: asyncio.StreamReaderProtocol(asyncio.StreamReader()), files["stdin"]
            )
            del files["stdin"]
            self._stdin = asyncio.StreamWriter(transport, protocol, None, loop)
        finally:
            for file in files.values():
                file.close()

    async def send(self, command: dict) -> dict:
        if self._proc is None or self._stdin is None:
            raise RuntimeError("CLI process is not started")
        if self._stdout_closed:
            raise self._stdout_closed_error()

        request = _normalize_command_payload(command)
        request_id = request.get("id")
        if not request_id:
            request_id = str(uuid.uuid4())
            request["id"] = request_id

        if "cmd" not in request:
            raise ValueError("command payload requires 'cmd'")
        if request_id in self._pending:
            raise ValueError(f"CLI request id {request_id!r} is already pending")

        payload = json.dumps(request, separators=(",", ":")) + "\n"
        fut: asyncio.Future[dict] = asyncio.get_running_loop().create_future()
        self._pending[request_id] = fut
        try:
            self._stdin.write(payload.encode())
            await self._stdin.drain()
            return await fut
        finally:
            if self._pending.get(request_id) is fut:
                self._pending.pop(request_id)
            if fut.done() and not fut.cancelled():
                # EOF may have failed the future while drain() was still pending.
                fut.exception()

    async def expect_event(
        self, predicate: Callable[[dict], bool], timeout: float
    ) -> dict:
        events = self._events

        async def _next_match() -> dict:
            while True:
                event = await events.get()
                if event is None:
                    events.put_nowait(None)
                    raise self._stdout_closed_error()
                if predicate(event):
                    return event

        return await asyncio.wait_for(_next_match(), timeout=timeout)

    def stderr_lines(self) -> list[str]:
        return list(self._stderr_log)

    def stdout_lines(self) -> list[dict]:
        return list(self._stdout_log)

    def _stdout_closed_error(self) -> RuntimeError:
        code = self._proc.returncode if self._proc is not None else None
        status = "" if code is None else f" (exit code {code})"
        return RuntimeError(f"CLI stdout closed{status}")

    async def wait_exit(self, timeout: float) -> int:
        """Waits for the CLI to exit and drains its output before returning.

        On timeout, fixture teardown can still use the process and its readers.
        """
        if self._proc is None:
            raise RuntimeError("CLI process is not started")
        async with asyncio.timeout(timeout):
            code = await self._proc.wait()
            await self._wait_for_output()
            self._forget()
            return code

    async def _wait_for_output(self) -> None:
        for task in (self._stdout_task, self._stderr_task):
            if task is not None:
                await asyncio.shield(task)

    async def _drain_stderr(self) -> None:
        assert self._proc is not None
        assert self._stderr is not None
        while True:
            try:
                line = await self._stderr.readline()
            except ValueError as error:
                self._stderr_log.append(f"stderr line exceeded stream limit: {error}")
                continue
            if not line:
                break
            self._stderr_log.append(line.decode(errors="replace").rstrip("\n"))

    async def _drain_stdout(self) -> None:
        assert self._proc is not None
        assert self._stdout is not None
        while True:
            try:
                line = await self._stdout.readline()
            except ValueError as error:
                self._stderr_log.append(f"stdout line exceeded stream limit: {error}")
                continue
            if not line:
                break

            text = line.decode(errors="replace").strip()
            if not text:
                continue

            try:
                msg = json.loads(text)
            except json.JSONDecodeError:
                self._stderr_log.append(f"invalid stdout json: {text}")
                continue
            if not isinstance(msg, dict):
                self._stderr_log.append(f"stdout JSON is not an object: {text}")
                continue
            self._stdout_log.append(msg)

            kind = msg.get("kind")
            if kind in {"ack", "result"}:
                request_id = msg.get("id")
                pending = self._pending.get(request_id) if isinstance(request_id, str) else None
                if pending is not None and not pending.done():
                    pending.set_result(msg)
            elif kind == "event":
                self._events.put_nowait(msg)

        self._stdout_closed = True
        for pending in self._pending.values():
            if not pending.done():
                pending.set_exception(self._stdout_closed_error())
        self._events.put_nowait(None)

    async def terminate(self) -> None:
        if self._proc is None:
            return
        try:
            if self._stdin is not None and not self._stdin.is_closing():
                self._stdin.close()
                with suppress(Exception):
                    await self._stdin.wait_closed()

            if self._proc.returncode is None:
                with suppress(ProcessLookupError):
                    self._proc.send_signal(signal.SIGTERM)
                try:
                    await asyncio.wait_for(self._proc.wait(), timeout=5.0)
                except asyncio.TimeoutError:
                    with suppress(ProcessLookupError):
                        self._proc.kill()
                    with suppress(Exception):
                        await self._proc.wait()

            await self._wait_for_output()
        finally:
            # Also runs when the stop is cancelled or times out part way.
            self.kill_now()

    async def crash(self) -> None:
        if self._proc is None:
            return

        if self._proc.returncode is None:
            self._proc.kill()
            with suppress(Exception):
                await self._proc.wait()

        await self._wait_for_output()
        self._forget()

    async def restart(self) -> None:
        await self.terminate()

        self._stdout_log.clear()
        self._stderr_log.clear()
        self._pending.clear()
        self._events = asyncio.Queue()
        self._stdout_closed = False
        self.identity_peer_id = None

        await self.start()


def _normalize_command_payload(command: dict) -> dict:
    request = dict(command)
    cmd = request.get("cmd")
    if not isinstance(cmd, str):
        return request

    args = request.get("args")
    normalized_args = dict(args) if isinstance(args, dict) else args

    if cmd == "add_contact" and isinstance(normalized_args, dict):
        if "contact_id" in normalized_args and "id" not in normalized_args:
            normalized_args["id"] = normalized_args.pop("contact_id")
        if "id" in normalized_args and "nickname" not in normalized_args:
            normalized_args["nickname"] = str(normalized_args["id"])

    if cmd in _UNIT_COMMANDS:
        if args is None or args == {}:
            request.pop("args", None)
        elif normalized_args is not args:
            request["args"] = normalized_args
        return request

    if args is None:
        request["args"] = {}
    elif normalized_args is not args:
        request["args"] = normalized_args

    return request
