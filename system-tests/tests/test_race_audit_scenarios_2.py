"""2026-12-18 network race audit, second wave (cli-system-2): end-to-end recreations.

See docs/findings/2026-12-18-network-race-audit/cli-system-2.md. Every test
here fails on the audited code; each names its finding in the failure message.
"""

from __future__ import annotations

import asyncio
import base64
import os
from pathlib import Path

import pytest

from harness.process import CliProcess
from harness.scenario import ScenarioRunner

SCENARIOS_ROOT = Path(__file__).resolve().parents[1] / "scenarios"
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
        await cli.expect_event(
            lambda event: event.get("type") == "ready", timeout=COMMAND_BOUND_SECONDS
        )
    return cli


@pytest.mark.asyncio
async def test_race_audit_malformed_command_is_answered_by_id(
    binaries: dict[str, str],
) -> None:
    """cli-2-1: a command that fails to deserialize must be answered by its id."""
    cli = await _start_host_cli(binaries)
    try:
        # Required `attachments` field missing: the envelope carries the id, the
        # command does not deserialize.
        try:
            response = await asyncio.wait_for(
                cli.send(
                    {
                        "id": "chat-1",
                        "cmd": "send_chat",
                        "args": {"contact_id": "bob", "text": "hello"},
                    }
                ),
                timeout=REPLY_BOUND_SECONDS,
            )
        except asyncio.TimeoutError:
            response = None
        errors = [
            line
            for line in cli.stdout_lines()
            if line.get("type") == "error" and line.get("id") is None
        ]
        assert isinstance(response, dict) and response.get("id") == "chat-1", (
            "BUG cli-2-1: a malformed command (send_chat without attachments) was never "
            f"answered by its request id within {REPLY_BOUND_SECONDS:.0f}s, so a frontend "
            "awaiting send() hangs; expected an ack with id chat-1 and ok false, observed "
            f"only uncorrelated error events: {errors}"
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
            SCENARIOS_ROOT / "race_audit_cli_2_malformed_command_answered.yaml"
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


