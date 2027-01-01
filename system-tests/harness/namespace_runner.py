from __future__ import annotations

import json
import os
import signal
import subprocess
import sys
import tempfile
from contextlib import suppress
from pathlib import Path
from typing import Final

_SYSTEM_TEST_ROOT: Final = Path(__file__).resolve().parents[1]
if str(_SYSTEM_TEST_ROOT) not in sys.path:
    sys.path.insert(0, str(_SYSTEM_TEST_ROOT))

from harness.discovery import (
    HttpReadinessProbe,
    ReadinessTimeoutError,
    wait_for_readiness,
)
from harness.namespace import (
    NamespaceContext,
    PreflightError,
    SubprocessCommandRunner,
    check_required_commands,
    read_context,
    configure_discovery_bridge,
    run_preflight,
)

_DISCOVERY_READY_TIMEOUT_SECONDS: Final = 30.0
# How long an interrupted command gets to stop by itself.
_INTERRUPT_GRACE_SECONDS: Final = 5.0
_INTERRUPT_POLL_SECONDS: Final = 0.2
_RUN_ARTIFACT_ENV: Final = "TELEPATHY_RUN_ARTIFACT_DIR"


class RunnerInterrupted(Exception):
    """Raised once an interrupted command and its process group have been stopped."""


def _private_run_directory(parent: Path, prefix: str) -> Path:
    parent.mkdir(parents=True, exist_ok=True)
    parent.chmod(0o700)
    path = Path(tempfile.mkdtemp(prefix=prefix, dir=parent))
    path.chmod(0o700)
    return path


def _artifact_root() -> Path:
    explicit = os.environ.get(_RUN_ARTIFACT_ENV)
    if explicit is not None:
        path = Path(explicit).resolve()
        path.mkdir(parents=True, exist_ok=True)
        path.chmod(0o700)
        return path
    artifact_parent = Path(
        os.environ.get("SYSTEM_TEST_ARTIFACTS_DIR", _SYSTEM_TEST_ROOT / "artifacts")
    ).resolve()
    return _private_run_directory(artifact_parent, "run-")


def _capture_command(path: Path, command: tuple[str, ...]) -> None:
    result = subprocess.run(command, capture_output=True, text=True, check=False)
    path.write_text(
        result.stdout + ("\n--- stderr ---\n" + result.stderr if result.stderr else ""),
        encoding="utf-8",
    )


def _capture_artifacts(
    artifact_root: Path, context: NamespaceContext, status: int | None
) -> None:
    commands = {
        "namespaces.txt": ("ip", "netns", "list"),
        "links.txt": ("ip", "-details", "link", "show"),
        "addresses.txt": ("ip", "addr", "show"),
        "routes.txt": ("ip", "route", "show", "table", "all"),
        "forwarding.txt": ("iptables", "-S", "FORWARD"),
        "qdiscs.txt": ("tc", "qdisc", "show"),
    }
    for name, command in commands.items():
        _capture_command(artifact_root / name, command)
    (artifact_root / "manifest.json").write_text(
        json.dumps(
            {
                "system_test_order_seed": os.environ.get("SYSTEM_TEST_ORDER_SEED"),
                "pytest_exit_status": status,
                "relay_url": f"http://{context.discovery_host}:3340",
                "pkarr_relay": f"http://{context.discovery_host}:8080/pkarr",
                "ip_forward": "enabled",
            },
            indent=2,
        ),
        encoding="utf-8",
    )


def _run_owned_command(command: list[str], environment: dict[str, str]) -> int:
    """Run pytest in owned process group and stop the whole group on interrupt."""
    interrupted = False

    def interrupt(_signum: int, _frame: object) -> None:
        # Raising here could cut the start or the cleanup below short.
        nonlocal interrupted
        interrupted = True

    previous_term = signal.signal(signal.SIGTERM, interrupt)
    previous_int = signal.signal(signal.SIGINT, interrupt)
    try:
        process = subprocess.Popen(
            command,
            cwd=_SYSTEM_TEST_ROOT.parent,
            env=environment,
            start_new_session=True,
        )
        while not interrupted:
            with suppress(subprocess.TimeoutExpired):
                return process.wait(timeout=_INTERRUPT_POLL_SECONDS)
        _stop_process_group(process)
        raise RunnerInterrupted()
    finally:
        signal.signal(signal.SIGTERM, previous_term)
        signal.signal(signal.SIGINT, previous_int)


def _stop_process_group(process: subprocess.Popen[bytes]) -> None:
    with suppress(ProcessLookupError):
        os.killpg(process.pid, signal.SIGTERM)
    with suppress(subprocess.TimeoutExpired):
        process.wait(timeout=_INTERRUPT_GRACE_SECONDS)
    # The launcher takes the services down next, so not even a worker that outlived its
    # leader may keep running.
    with suppress(ProcessLookupError):
        os.killpg(process.pid, signal.SIGKILL)
    process.wait()


def _log(path: Path, line: str) -> None:
    # The launcher sends the stderr of the runner and the tests to the same file.
    with path.open("a", encoding="utf-8") as log:
        log.write(f"{line}\n")


def _run_system_tests(command: list[str], context: NamespaceContext) -> int:
    artifact_root = _artifact_root()
    runner_log = artifact_root / "runner.log"
    try:
        configure_discovery_bridge(SubprocessCommandRunner(), context)
        wait_for_readiness(
            (
                HttpReadinessProbe(context.discovery_host, 3340, "/"),
                HttpReadinessProbe(context.discovery_host, 8080, "/pkarr"),
            ),
            _DISCOVERY_READY_TIMEOUT_SECONDS,
        )
        environment = os.environ | {
            "SYSTEM_TEST_ARTIFACTS_DIR": str(artifact_root),
            "TELEPATHY_DISCOVERY_LOG_DIR": str(artifact_root),
        }
        returncode = _run_owned_command(command, environment)
        _log(runner_log, f"pytest exit status: {returncode}")
        _capture_artifacts(artifact_root, context, returncode)
        return returncode
    except RunnerInterrupted:
        _log(runner_log, "runner interrupted; owned processes stopped")
        _capture_artifacts(artifact_root, context, 130)
        return 130
    except (
        OSError,
        PreflightError,
        ReadinessTimeoutError,
        subprocess.SubprocessError,
    ) as error:
        _log(runner_log, f"namespace runner failed: {error}")
        _capture_artifacts(artifact_root, context, None)
        print(
            f"namespace runner failed; artifacts: {artifact_root}: {error}",
            file=sys.stderr,
        )
        return 2


def main(argv: list[str]) -> int:
    command = argv[1:] if argv[:1] == ["--"] else argv
    try:
        context = read_context()
        check_required_commands(context.environment)
        run_preflight(SubprocessCommandRunner(), context)
    except PreflightError as error:
        print(f"namespace preflight failed: {error}", file=sys.stderr)
        return 2

    if not command:
        print(f"namespace preflight passed ({context.environment})")
        return 0
    return _run_system_tests(command, context)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
