"""What a launcher stops and removes when its tests end or a signal arrives."""

from __future__ import annotations

import contextlib
import ctypes
import os
import signal
import subprocess
import time
from pathlib import Path

import pytest

from tests.launchers.stand_in_commands import (
    ALL_LAUNCHERS,
    COMPOSE_DOWN,
    fail_docker,
    kill_all,
    launcher_that_logs,
    launcher_with_fake_commands,
    nothing_is_left,
    process_is_running,
    read_pids,
    skip_if_launcher_refuses_root,
    wait_for_line,
    write_fake_command,
)


@pytest.mark.parametrize("tests_stop", [True, False], ids=["tests stop", "tests ignore SIGTERM"])
@pytest.mark.parametrize(("sent", "status"), [(signal.SIGTERM, 143), (signal.SIGINT, 130)])
@pytest.mark.parametrize(
    "launcher", ["run-in-user-namespace.sh", "run-privileged.sh", "browser/run.sh"]
)
def test_terminated_launcher_stops_its_tests_and_cleans_up(
    tmp_path: Path, launcher: str, sent: signal.Signals, status: int, tests_stop: bool
) -> None:
    """Bash runs a trap only once the foreground command has ended, so a launcher that
    waited for pytest in the foreground ignored the signal until the tests were done."""
    skip_if_launcher_refuses_root(launcher)

    commands = tmp_path / "commands"
    commands.mkdir()
    log = tmp_path / "log"
    write_fake_command(commands / "cargo", "exit 0")
    write_fake_command(commands / "docker", f'printf "docker %s\\n" "$*" >> "{log}"')
    write_fake_command(
        commands / "sysctl",
        f'if [[ "$1" == -n ]]; then echo 0; else printf "sysctl %s\\n" "$*" >> "{log}"; fi',
    )
    # Runs the command as sudo does, and passes a signal on by being that command.
    write_fake_command(
        commands / "sudo",
        'if [[ "$1" == -n ]]; then exit 0; fi\n'
        'if [[ "$1" == -E ]]; then shift; while [[ "$1" == *=* ]]; do shift; done; fi\n'
        'exec "$@"',
    )
    for command in ("ip", "chown"):
        write_fake_command(commands / command, f'printf "{command} %s\\n" "$*" >> "{log}"')
    # The user-namespace launcher reaches its tests through these two.
    write_fake_command(
        commands / "unshare",
        'while [[ "$1" == --* ]]; do shift; done\nexec "$@"',
    )
    slirp_pid = tmp_path / "slirp-pid"
    write_fake_command(
        commands / "slirp4netns",
        f'echo $$ > "{slirp_pid}"; echo ready >&3; while true; do sleep 0.1; done',
    )
    # The launcher counts its grace period in sleeps of one second.
    write_fake_command(
        commands / "sleep",
        f'if [[ "$1" == 1 ]]; then echo "waited a second" >> "{log}"; fi\nexec /bin/sleep 0.01',
    )
    pids = tmp_path / "pids"
    on_term = f'printf "tests stopped\\n" >> "{log}"; kill "$worker"; exit 143' if tests_stop else ""
    write_fake_command(
        commands / "python3",
        'if [[ "$1" == *wait-for-discovery.py ]]; then exit 0; fi\n'
        f"trap '{on_term}' TERM\n"
        '/bin/sleep 300 & worker=$!\n'
        f'echo "$worker" > "{pids}"; echo $$ >> "{pids}"\n'
        f'printf "tests started\\n" >> "{log}"\n'
        "while true; do sleep 0.1; done",
    )
    with (tmp_path / "stderr").open("wb") as stderr:
        process = subprocess.Popen(
            [str(Path(__file__).parents[2] / launcher), "python3", "-m", "pytest"],
            env=os.environ
            | {
                "PATH": f"{commands}:{os.environ['PATH']}",
                "HOME": str(tmp_path),
                "TMPDIR": str(tmp_path),
                "SYSTEM_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
                "BROWSER_TEST_ARTIFACTS_DIR": str(tmp_path / "artifacts"),
            },
            stdout=subprocess.DEVNULL,
            stderr=stderr,
            # A pytest that was started as a background job of a script ignores SIGINT,
            # and bash cannot trap a signal that was ignored when it started.
            preexec_fn=lambda: signal.signal(sent, signal.SIG_DFL),
        )
    try:
        deadline = time.monotonic() + 30
        while not (log.exists() and "tests started" in log.read_text(encoding="utf-8")):
            assert time.monotonic() < deadline, "the launcher never started the tests"
            assert process.poll() is None, "the launcher exited before the tests started"
            time.sleep(0.05)

        process.send_signal(sent)
        exit_status = process.wait(timeout=30)
        started = read_pids(pids) + read_pids(slirp_pid)
        survivors = [pid for pid in started if process_is_running(pid)]
    finally:
        process.kill()
        process.wait()
        kill_all(read_pids(pids) + read_pids(slirp_pid))

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == status
    assert survivors == [], "the tests outlived their launcher"
    assert ("tests stopped" in lines) == tests_stop
    killed = "had to be killed" in (tmp_path / "stderr").read_text(encoding="utf-8")
    assert killed == (not tests_stop)
    assert list(tmp_path.glob("telepathy-*-tests-*")) == [], "the state folder is left"
    if launcher == "run-privileged.sh":
        # The host gets back what the launcher changed.
        assert "ip addr del 192.168.253.1/32 dev lo" in lines
        assert lines.index("sysctl -w net.ipv4.ip_forward=1") < lines.index(
            "sysctl -w net.ipv4.ip_forward=0"
        )
        assert any(line.startswith("chown -R ") for line in lines)
    compose_down = f"docker compose -f {Path(__file__).parents[2] / 'docker-compose.yml'} down"
    assert compose_down in lines
    if tests_stop:
        assert lines.index("tests stopped") < lines.index(compose_down)
        assert lines.count("waited a second") < 30, "the launcher waited out its grace period"


@pytest.mark.parametrize("second", [signal.SIGTERM, signal.SIGINT])
@pytest.mark.parametrize(
    "launcher", ["run-in-user-namespace.sh", "run-privileged.sh", "browser/run.sh"]
)
def test_second_signal_does_not_cut_the_cleanup_short(
    tmp_path: Path, launcher: str, second: signal.Signals
) -> None:
    skip_if_launcher_refuses_root(launcher)
    log = tmp_path / "log"
    command, environment = launcher_with_fake_commands(
        tmp_path, launcher, f'echo "tests started" >> "{log}"; while true; do sleep 0.1; done'
    )
    commands = tmp_path / "commands"
    may_finish = tmp_path / "may-finish"
    write_fake_command(
        commands / "docker",
        'if [[ "$*" == *" down" ]]; then\n'
        f'  echo "services stopping" >> "{log}"\n'
        f'  while [[ ! -e "{may_finish}" ]]; do sleep 0.02; done\n'
        f'  echo "services stopped" >> "{log}"\n'
        "fi",
    )
    for name in ("ip", "sysctl"):
        write_fake_command(commands / name, f'echo "{name} $*" >> "{log}"; echo 0')
    # The user-namespace launcher reaches its tests through these two.
    write_fake_command(
        commands / "unshare",
        'while [[ "$1" == --* ]]; do shift; done\nexec "$@"',
    )
    write_fake_command(
        commands / "slirp4netns", "echo ready >&3; while true; do sleep 0.1; done"
    )

    process = subprocess.Popen(
        command, env=environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
    )
    try:
        wait_for_line(process, log, "tests started")
        process.send_signal(signal.SIGTERM)
        wait_for_line(process, log, "services stopping")
        process.send_signal(second)
        may_finish.touch()
        exit_status = process.wait(timeout=30)
    finally:
        may_finish.touch()
        process.kill()
        process.wait()

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == 143
    assert "services stopped" in lines
    assert list(tmp_path.glob("telepathy-*-tests-*")) == [], "the state folder is left"
    if launcher == "run-privileged.sh":
        assert "ip addr del 192.168.253.1/32 dev lo" in lines
        assert "sysctl -w net.ipv4.ip_forward=0" in lines


@pytest.mark.parametrize("launcher", ALL_LAUNCHERS)
def test_launcher_does_not_wait_for_tests_that_bash_lost_track_of(
    tmp_path: Path, launcher: str
) -> None:
    """Bash can lose the end of a background job when a trap interrupts the wait for it,
    as a Ctrl-C for the launcher and the tests alike does. It lists the job as running
    from then on. That race cannot be forced, so this replaces "jobs" with one that never
    forgets a job."""
    skip_if_launcher_refuses_root(launcher)
    log = tmp_path / "log"
    command, environment, _ = launcher_that_logs(
        tmp_path,
        launcher,
        f"""trap 'echo "tests stopped" >> "{log}"; exit 143' TERM\n"""
        "while true; do sleep 0.1; done",
    )
    seen = tmp_path / "seen-jobs"
    forgetful = tmp_path / "jobs.sh"
    forgetful.write_text(
        f'jobs() {{ builtin jobs "$@" >> "{seen}"; sort -u "{seen}"; }}\n', encoding="utf-8"
    )
    # The launcher counts its grace period in sleeps of one second.
    write_fake_command(
        tmp_path / "commands" / "sleep",
        f'if [[ "$1" == 1 ]]; then echo "waited a second" >> "{log}"; fi\nexec /bin/sleep 0.01',
    )

    with (tmp_path / "stderr").open("wb") as stderr:
        process = subprocess.Popen(
            command,
            env=environment | {"BASH_ENV": str(forgetful)},
            stdout=subprocess.DEVNULL,
            stderr=stderr,
        )
    try:
        wait_for_line(process, log, "tests started")
        process.send_signal(signal.SIGTERM)
        exit_status = process.wait(timeout=30)
    finally:
        process.kill()
        process.wait()

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == 143
    assert "tests stopped" in lines
    assert lines.count("waited a second") < 30, "the launcher waited out its grace period"
    assert "had to be killed" not in (tmp_path / "stderr").read_text(encoding="utf-8")
    nothing_is_left(tmp_path)


@pytest.mark.parametrize("tests_end", [True, False], ids=["the tests end", "the tests go on"])
@pytest.mark.parametrize("launcher", ALL_LAUNCHERS)
def test_launcher_kills_what_its_tests_leave_running(
    tmp_path: Path, launcher: str, tests_end: bool
) -> None:
    """A process two levels below the tests. When the tests end at SIGTERM, it is no longer
    below the launcher's job. When they go on, they can start it after the launcher looked."""
    skip_if_launcher_refuses_root(launcher)
    left_running = tmp_path / "left-running-pid"
    log = tmp_path / "log"
    leave_one_running = (
        f'( ( echo "$BASHPID" > "{left_running}"; while true; do /bin/sleep 0.1; done ) & wait ) &'
    )
    if tests_end:
        tests = (
            f"{leave_one_running}\n"
            f"""trap 'echo "tests stopped" >> "{log}"; exit 143' TERM\n"""
            f'while [[ ! -s "{left_running}" ]]; do /bin/sleep 0.01; done\n'
        )
        # Bash runs the trap at once in "wait", so the tests are gone right after the signal.
        go_on = "wait"
    else:
        tests = f"trap '{leave_one_running}' TERM\n"
        go_on = "while true; do /bin/sleep 0.1; done"
    command, environment, _ = launcher_that_logs(
        tmp_path,
        launcher,
        f'{tests}echo "ready for the signal" >> "{log}"\n{go_on}',
    )
    # The launcher counts its grace period in sleeps of one second.
    write_fake_command(
        tmp_path / "commands" / "sleep",
        f'if [[ "$1" == 1 ]]; then echo "waited a second" >> "{log}"; fi\nexec /bin/sleep 0.01',
    )

    with (tmp_path / "stderr").open("wb") as stderr:
        process = subprocess.Popen(
            command, env=environment, stdout=subprocess.DEVNULL, stderr=stderr
        )
    try:
        wait_for_line(process, log, "ready for the signal")
        process.send_signal(signal.SIGTERM)
        exit_status = process.wait(timeout=30)
        survivors = [pid for pid in read_pids(left_running) if process_is_running(pid)]
    finally:
        process.kill()
        process.wait()
        kill_all(read_pids(left_running))

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == 143
    assert ("tests stopped" in lines) == tests_end
    assert survivors == [], "a process of the tests outlived the launcher"
    assert lines.count("waited a second") >= 30, "it was not given the grace period"
    stderr_text = (tmp_path / "stderr").read_text(encoding="utf-8")
    assert "the tests had to be killed after 30 seconds." in stderr_text
    assert COMPOSE_DOWN in lines
    nothing_is_left(tmp_path)


@pytest.mark.parametrize("launcher", ALL_LAUNCHERS)
def test_launcher_does_not_wait_for_a_process_that_nobody_collected(
    tmp_path: Path, launcher: str
) -> None:
    """A process that has ended stays in the process table until its parent collects it.
    The first process of a container can leave that undone for the processes it inherits,
    and here this process inherits them and does."""
    skip_if_launcher_refuses_root(launcher)
    log = tmp_path / "log"
    command, environment, _ = launcher_that_logs(
        tmp_path,
        launcher,
        "/bin/sleep 300 & worker=$!\n"
        f"""trap 'echo "tests stopped" >> "{log}"; kill "$worker"; exit 143' TERM\n"""
        f'echo "ready for the signal" >> "{log}"\n'
        "while true; do /bin/sleep 0.1; done",
    )
    # The launcher counts its grace period in sleeps of one second.
    write_fake_command(
        tmp_path / "commands" / "sleep",
        f'if [[ "$1" == 1 ]]; then echo "waited a second" >> "{log}"; fi\nexec /bin/sleep 0.01',
    )
    libc = ctypes.CDLL(None, use_errno=True)
    inherit_orphans = 36  # PR_SET_CHILD_SUBREAPER
    assert libc.prctl(inherit_orphans, 1, 0, 0, 0) == 0, os.strerror(ctypes.get_errno())

    try:
        with (tmp_path / "stderr").open("wb") as stderr:
            process = subprocess.Popen(
                command, env=environment, stdout=subprocess.DEVNULL, stderr=stderr
            )
        try:
            wait_for_line(process, log, "ready for the signal")
            process.send_signal(signal.SIGTERM)
            exit_status = process.wait(timeout=30)
        finally:
            process.kill()
            process.wait()
    finally:
        libc.prctl(inherit_orphans, 0, 0, 0, 0)
        with contextlib.suppress(ChildProcessError):
            while os.waitpid(-1, os.WNOHANG) != (0, 0):
                pass

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == 143
    assert "tests stopped" in lines
    assert lines.count("waited a second") < 30, "the launcher waited out its grace period"
    assert "had to be killed" not in (tmp_path / "stderr").read_text(encoding="utf-8")
    nothing_is_left(tmp_path)


def test_namespace_launcher_kills_a_slirp4netns_that_ignores_its_signal(tmp_path: Path) -> None:
    skip_if_launcher_refuses_root("run-in-user-namespace.sh")
    command, environment, log = launcher_that_logs(tmp_path, "run-in-user-namespace.sh")
    commands = tmp_path / "commands"
    write_fake_command(
        commands / "slirp4netns",
        f"""trap '' TERM INT\necho $$ > "{tmp_path}/slirp-pid"; echo ready >&3\n"""
        "while true; do /bin/sleep 0.1; done",
    )
    # The launcher counts its grace period in sleeps of one second.
    write_fake_command(
        commands / "sleep",
        f'if [[ "$1" == 1 ]]; then echo "waited a second" >> "{log}"; fi\nexec /bin/sleep 0.01',
    )

    with (tmp_path / "stderr").open("wb") as stderr:
        process = subprocess.Popen(
            command, env=environment, stdout=subprocess.DEVNULL, stderr=stderr
        )
    try:
        exit_status = process.wait(timeout=30)
        survivors = [pid for pid in read_pids(tmp_path / "slirp-pid") if process_is_running(pid)]
    finally:
        process.kill()
        process.wait()
        kill_all(read_pids(tmp_path / "slirp-pid"))

    lines = log.read_text(encoding="utf-8").splitlines()
    assert exit_status == 0
    assert "tests started" in lines
    assert survivors == [], "slirp4netns outlived the launcher"
    assert lines.count("waited a second") == 30
    stderr_text = (tmp_path / "stderr").read_text(encoding="utf-8")
    assert "slirp4netns had to be killed after 30 seconds." in stderr_text
    assert COMPOSE_DOWN in lines
    nothing_is_left(tmp_path)


@pytest.mark.parametrize("launcher", ALL_LAUNCHERS)
def test_cleanup_goes_on_after_a_step_that_fails(tmp_path: Path, launcher: str) -> None:
    skip_if_launcher_refuses_root(launcher)
    command, environment, log = launcher_that_logs(tmp_path, launcher, "exit 7")
    fail_docker(tmp_path, log, "logs", "down")

    result = subprocess.run(command, env=environment, capture_output=True, text=True, timeout=60)

    lines = log.read_text(encoding="utf-8").splitlines()
    assert result.returncode == 7, result.stderr
    assert "docker cannot do that" in result.stderr
    after_down = lines[lines.index(COMPOSE_DOWN) + 1 :]
    if launcher == "run-privileged.sh":
        assert after_down[:2] == ["ip addr del 192.168.253.1/32 dev lo", "sysctl -w net.ipv4.ip_forward=0"]
        assert after_down[2].startswith("chown -R ")
    nothing_is_left(tmp_path)
    [run] = (tmp_path / "artifacts").glob("run-*")
    assert (run / "relay.log").is_file() and (run / "dns.log").is_file()
