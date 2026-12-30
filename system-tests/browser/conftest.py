"""Fixtures for browser end-to-end tests."""

from __future__ import annotations

import asyncio
import contextlib
import functools
import http.server
import json
import os
import sys
import threading
from collections.abc import AsyncIterator, Awaitable, Callable, Iterator
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

import pytest
from playwright.async_api import Browser, async_playwright

BROWSER_TEST_ROOT = Path(__file__).resolve().parent
SYSTEM_TEST_ROOT = BROWSER_TEST_ROOT.parent
REPO_ROOT = SYSTEM_TEST_ROOT.parent

if str(SYSTEM_TEST_ROOT) not in sys.path:
    sys.path.insert(0, str(SYSTEM_TEST_ROOT))

from harness.process import CliProcess, kill_leftover_cli_processes, terminate_all  # noqa: E402
from peers import DNS_ORIGIN_DOMAIN, Discovery, NativePeer, new_identity  # noqa: E402
from web_app import ALL_PERMISSIONS, WebApp, network_settings  # noqa: E402

CLI_STARTUP_TIMEOUT = 30.0


def pytest_addoption(parser: pytest.Parser) -> None:
    parser.addoption(
        "--web-build",
        default=os.environ.get("BROWSER_TEST_WEB_BUILD", str(REPO_ROOT / "build" / "web")),
        help="Directory holding the output of 'flutter build web'.",
    )
    parser.addoption(
        "--artifacts-dir",
        default=os.environ.get(
            "BROWSER_TEST_ARTIFACTS_DIR", str(BROWSER_TEST_ROOT / "artifacts")
        ),
        help="Where failed tests save screenshots, browser consoles and CLI output.",
    )


@pytest.hookimpl(hookwrapper=True)
def pytest_runtest_makereport(item: pytest.Item, call: pytest.CallInfo[Any]) -> Any:
    outcome = yield
    report = outcome.get_result()
    setattr(item, f"rep_{report.when}", report)


def _failed(request: pytest.FixtureRequest) -> bool:
    return any(
        getattr(getattr(request.node, f"rep_{when}", None), "failed", False)
        for when in ("setup", "call")
    )


@pytest.fixture
def artifact_dir(request: pytest.FixtureRequest) -> Iterator[Callable[[], Path]]:
    """Returns a function that creates this test's artifact directory on demand."""
    root = Path(request.config.getoption("artifacts_dir")).resolve()
    stamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%SZ")
    safe = "".join(c if c.isalnum() or c in "-_." else "_" for c in request.node.nodeid)
    path = root / f"{safe}__{stamp}"

    def create() -> Path:
        path.mkdir(parents=True, exist_ok=True)
        return path

    yield create


@pytest.fixture(scope="session")
def discovery() -> Discovery:
    return Discovery(os.environ.get("TELEPATHY_DISCOVERY_HOST", "127.0.0.1"))


@pytest.fixture
async def disconnecting_caller(
    discovery: Discovery,
) -> AsyncIterator[tuple[asyncio.subprocess.Process, str]]:
    binary = REPO_ROOT / "rust" / "target" / "debug" / "examples" / "disconnecting_caller"
    if not binary.is_file():
        raise pytest.UsageError(f"{binary} not found; run system-tests/build.sh --browser")
    process = await asyncio.create_subprocess_exec(
        binary,
        discovery.relay_url,
        discovery.pkarr_relay,
        stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE,
    )
    try:
        assert process.stdout is not None
        identity = await asyncio.wait_for(process.stdout.readline(), CLI_STARTUP_TIMEOUT)
        peer_id = identity.decode().strip()
        assert peer_id, "scripted caller exited before publishing its peer ID"
        await discovery.wait_for_pkarr_record(peer_id)
        yield process, peer_id
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()


@pytest.fixture(scope="session")
def web_url(pytestconfig: pytest.Config, discovery: Discovery) -> Iterator[str]:
    """Serves the web build with its production (Cloudflare Pages) headers.

    The CSP also allows the local relay and PKARR server, which use http: and ws:.
    """
    directory = Path(pytestconfig.getoption("web_build")).resolve()
    if not (directory / "pkg" / "telepathy_core_bg.wasm").is_file():
        raise pytest.UsageError(
            f"{directory} is not a web build; run web/build_web.sh, then "
            "'flutter build web --debug --no-web-resources-cdn'"
        )
    headers = pages_headers(directory / "_headers", discovery.connect_sources())
    with serve_pages(directory, headers) as url:
        yield url


@contextlib.contextmanager
def serve_pages(directory: Path, headers: list[tuple[str, str]]) -> Iterator[str]:
    """Serves the directory with these headers on a loopback port, and yields its URL."""

    class PagesHandler(http.server.SimpleHTTPRequestHandler):
        def end_headers(self) -> None:
            for name, value in headers:
                self.send_header(name, value)
            super().end_headers()

        def log_message(self, format: str, *args: Any) -> None:
            pass

    handler = functools.partial(PagesHandler, directory=str(directory))
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}/"
        finally:
            server.shutdown()
            thread.join()


def pages_headers(path: Path, connect_sources: list[str]) -> list[tuple[str, str]]:
    scope, *lines = path.read_text(encoding="utf-8").strip().splitlines()
    if scope != "/*" or any(not line.startswith("  ") for line in lines):
        raise ValueError("Expected a single /* rule in the Pages _headers file")
    headers = []
    for line in lines:
        name, value = line.strip().split(": ", 1)
        if name == "Content-Security-Policy":
            if "connect-src 'self'" not in value:
                raise ValueError(f"CSP has no connect-src 'self' to extend: {value}")
            value = value.replace(
                "connect-src 'self'", " ".join(["connect-src 'self'", *connect_sources])
            )
        headers.append((name, value))
    return headers


@pytest.fixture
async def browser() -> AsyncIterator[Browser]:
    async with async_playwright() as playwright:
        executable = os.environ.get("BROWSER_TEST_CHROMIUM")
        browser = await playwright.chromium.launch(
            executable_path=executable or None,
            # Playwright's default headless shell cannot refuse a permission.
            channel=None if executable else "chromium",
            args=[
                # Chromium's fake microphone plays a beep each second, so a
                # call carries real audio without a sound card.
                "--use-fake-device-for-media-stream",
                "--autoplay-policy=no-user-gesture-required",
                "--enable-unsafe-swiftshader",
            ],
        )
        try:
            yield browser
        finally:
            await browser.close()


@pytest.fixture
async def open_app(
    request: pytest.FixtureRequest,
    browser: Browser,
    web_url: str,
    discovery: Discovery,
    artifact_dir: Callable[[], Path],
) -> AsyncIterator[Callable[..., Awaitable[WebApp]]]:
    """Opens the app in a fresh browser profile (its own storage and identity), or in
    another tab of the profile that `beside` runs in."""
    apps: list[WebApp] = []

    async def open_one(name: str, beside: WebApp | None = None) -> WebApp:
        if beside is None:
            context = await browser.new_context(
                permissions=ALL_PERMISSIONS,
                viewport={"width": 1280, "height": 800},
            )
        else:
            context = beside.context
        try:
            app = await WebApp.launch(
                name,
                context,
                web_url,
                network_settings(discovery.relay_url, discovery.pkarr_relay),
                first_launch=beside is None,
            )
        except BaseException:
            page = context.pages[-1] if context.pages else None
            if page is not None:
                await _save_page(artifact_dir(), name, page, [])
            await context.close()
            raise
        apps.append(app)
        return app

    yield open_one

    for app in apps:
        if _failed(request):
            await _save_page(artifact_dir(), app.name, app.page, app.console)
        await app.context.close()
    # A Rust panic traps out of the current wasm call and the page keeps
    # running, so fail the test even when its own assertions passed.
    errors = {app.name: app.page_errors for app in apps if app.page_errors}
    if errors and not _failed(request):
        directory = artifact_dir()
        for app in apps:
            (directory / f"{app.name}-console.log").write_text("\n".join(app.console))
        pytest.fail(f"uncaught browser errors: {json.dumps(errors, indent=2)}", pytrace=False)


async def _save_page(directory: Path, name: str, page: Any, console: list[str]) -> None:
    try:
        await page.screenshot(path=str(directory / f"{name}.png"), full_page=True)
        snapshot = await page.locator("flt-semantics-host").aria_snapshot(timeout=5_000)
        (directory / f"{name}-semantics.yaml").write_text(snapshot)
    except Exception as error:  # noqa: BLE001 - best effort on a failing page
        (directory / f"{name}-capture-error.txt").write_text(repr(error))
    (directory / f"{name}-console.log").write_text("\n".join(console))


@pytest.fixture
async def start_cli(
    request: pytest.FixtureRequest,
    discovery: Discovery,
    artifact_dir: Callable[[], Path],
) -> AsyncIterator[Callable[..., Awaitable[NativePeer]]]:
    binary = os.environ.get(
        "TELEPATHY_CLI_BINARY", str(REPO_ROOT / "rust" / "target" / "debug" / "telepathy-cli")
    )
    if not Path(binary).is_file():
        raise pytest.UsageError(f"telepathy-cli not found at {binary}; run system-tests/build.sh")
    peers: list[NativePeer] = []

    async def start(
        name: str, sorts_before: str | None = None, same_identity_as: NativePeer | None = None
    ) -> NativePeer:
        process = CliProcess(
            binary,
            namespace=None,
            listen_port=0,
            bind_addresses=["127.0.0.1"],
            relay_url=discovery.relay_url,
            dns_endpoint=discovery.dns_endpoint,
            dns_origin_domain=DNS_ORIGIN_DOMAIN,
            pkarr_relay=discovery.pkarr_relay,
        )
        if same_identity_as is None:
            key, peer_id = new_identity(sorts_before)
        else:
            key, peer_id = same_identity_as.secret_key, same_identity_as.peer_id
        peer = NativePeer(name, process, peer_id, key)
        peers.append(peer)
        await process.start()
        await peer.event(lambda e: e.get("type") == "ready", CLI_STARTUP_TIMEOUT)
        await peer.command("set_identity", key_b64=key)
        await peer.command("start_manager")
        await peer.event(
            lambda e: e.get("type") == "manager_active" and "Active" in e, CLI_STARTUP_TIMEOUT
        )
        await discovery.wait_for_pkarr_record(peer_id)
        return peer

    yield start

    try:
        await terminate_all(peer.process for peer in peers)
    finally:
        kill_leftover_cli_processes()
        if _failed(request):
            directory = artifact_dir()
            for peer in peers:
                (directory / f"{peer.name}-cli.json").write_text(
                    json.dumps(
                        {
                            "peer_id": peer.peer_id,
                            "stdout": peer.process.stdout_lines(),
                            "stderr": peer.process.stderr_lines(),
                        },
                        indent=2,
                    )
                )
