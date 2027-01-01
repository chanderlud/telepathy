"""Checks the browser harness itself on pages that misbehave: a check that cannot fail
would let every call test pass."""

from __future__ import annotations

import asyncio
import base64
import json
import os
import re
import subprocess
import sys
import threading
from collections.abc import AsyncIterator, Iterator
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from playwright.async_api import Browser

import peers
import web_app
from conftest import BROWSER_TEST_ROOT, serve_pages
from peers import Discovery, NativePeer, new_identity
from web_app import ALL_PERMISSIONS, WATCH_MICROPHONE, WebApp, network_settings

OPEN_MICROPHONE = "navigator.mediaDevices.getUserMedia({audio: true})"


@pytest.fixture(autouse=True)
def short_timeouts(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(web_app, "UI_TIMEOUT_MS", 2_000)
    monkeypatch.setattr(web_app, "NETWORK_TIMEOUT_MS", 1_000)


@pytest.fixture
async def app(browser: Browser, tmp_path: Path) -> AsyncIterator[WebApp]:
    """An empty page behind the methods that drive the app."""
    (tmp_path / "index.html").write_text("<title>empty</title>", encoding="utf-8")
    with serve_pages(tmp_path, []) as url:
        context = await browser.new_context(permissions=ALL_PERMISSIONS)
        await context.add_init_script(WATCH_MICROPHONE)
        page = await context.new_page()
        await page.goto(url)
        yield WebApp("ingrid-browser", context, page)
        await context.close()


async def _show(app: WebApp, body: str) -> None:
    await app.page.evaluate("html => { document.body.innerHTML = html; }", body)


async def test_microphone_checks_see_what_the_page_opened(app: WebApp) -> None:
    await app.expect_microphone_requests(0)
    await app.expect_microphone_tracks()
    with pytest.raises(AssertionError, match=r"requests is 0, expected 1"):
        await app.expect_microphone_requests(1)

    await app.page.evaluate(f"async () => {{ window.stream = await {OPEN_MICROPHONE}; }}")
    await app.expect_microphone_requests(1)
    await app.expect_microphone_tracks("live")
    with pytest.raises(AssertionError, match=r"\['live'\], expected \['ended'\]"):
        await app.expect_microphone_tracks("ended")

    # The state may change while the check waits.
    await app.page.evaluate("() => { setTimeout(() => stream.getTracks()[0].stop(), 300); }")
    await app.expect_microphone_tracks("ended")

    await app.page.evaluate(
        f"""async () => {{
            window.audio = new AudioContext();
            audio.createMediaStreamSource(await {OPEN_MICROPHONE});
        }}"""
    )
    await app.expect_microphone_contexts("running")
    with pytest.raises(AssertionError, match="expected"):
        await app.expect_microphone_contexts("closed")
    await app.page.evaluate("() => audio.close()")
    await app.expect_microphone_contexts("closed")
    await app.expect_microphone_tracks("ended", "live")


async def test_held_microphone_reaches_the_page_only_once_released(app: WebApp) -> None:
    await app.hold_microphone()
    await app.page.evaluate(
        f"() => {{ window.opened = []; {OPEN_MICROPHONE}.then(() => opened.push('held')); }}"
    )
    await app.expect_microphone_tracks("live")
    # Only the next request is held.
    await app.page.evaluate(f"async () => {{ await {OPEN_MICROPHONE}; opened.push('later'); }}")
    assert await app.page.evaluate("opened") == ["later"]

    await app.release_microphone()

    await app.page.wait_for_function("opened.length === 2", timeout=2_000)
    await app.expect_microphone_tracks("live", "live")


async def test_refused_microphone_fails_for_the_page_until_it_is_allowed(app: WebApp) -> None:
    attempt = f"{OPEN_MICROPHONE}.then(() => 'opened', error => error.name)"

    await app.refuse_microphone()
    assert await app.page.evaluate(attempt) == "NotAllowedError"
    await app.allow_microphone()
    assert await app.page.evaluate(attempt) == "opened"

    await app.expect_microphone_requests(2)
    await app.expect_microphone_tracks("live")


async def test_worklet_failure_and_object_urls_are_what_the_page_sees(app: WebApp) -> None:
    await app.watch_object_urls()
    await app.page.evaluate("() => { window.url = URL.createObjectURL(new Blob(['ø'])); }")
    assert await app.open_object_urls() == 1
    assert await app.page.evaluate("fetch(url).then(response => response.text())") == "ø"
    await app.page.evaluate("() => URL.revokeObjectURL(url)")
    assert await app.open_object_urls() == 0
    assert await app.page.evaluate("fetch(url).then(() => 'open', () => 'revoked')") == "revoked"

    await app.fail_audio_worklet()
    load = "new AudioContext().audioWorklet.addModule('x.js').catch(error => error.message)"
    assert await app.page.evaluate(load) == "blocked by the test"


async def test_typing_survives_a_field_that_drops_the_first_text(app: WebApp) -> None:
    await _show(app, "<input aria-label='Nickname'>")
    field = app.page.get_by_role("textbox", name="Nickname")
    await app.page.evaluate(
        """() => {
            const field = document.querySelector('input');
            let drop = true;
            field.addEventListener('input', () => { if (drop) { drop = false; field.value = ''; } });
        }"""
    )
    await app._type_into(field, "Tomás 🎧")
    assert await field.input_value() == "Tomás 🎧"

    await app.page.evaluate(
        "() => { const field = document.querySelector('input');"
        " field.addEventListener('input', () => { field.value = 'stuck'; }); }"
    )
    with pytest.raises(AssertionError):
        await app._type_into(field, "Kenji")


async def test_pressing_a_button_the_app_ignores_at_first(app: WebApp) -> None:
    await _show(app, "<button aria-label='Call icon'></button><div id=result></div>")
    await app.page.evaluate(
        """() => {
            window.presses = 0;
            document.querySelector('button').addEventListener('click', () => {
                if (++presses === 2) result.innerHTML = "<button aria-label='End call icon'>x</button>";
            });
        }"""
    )
    await app.call_again()
    assert await app.page.evaluate("presses") == 2

    await _show(app, "<button aria-label='Call icon'>x</button>")
    with pytest.raises(AssertionError, match="ingrid-browser: pressing .* never showed"):
        await app.call_again()


CALL = "<button aria-label='Call icon'>x</button>"
END = "<button aria-label='End call icon'>x</button>"
CHAT = "<input aria-label='Message Tomás'>"
CHAT_OFF = "<input aria-label='Message Tomás' disabled>"


@pytest.mark.parametrize(
    ("shown", "active", "ended"),
    [
        (END + CHAT, True, False),
        (END + CHAT_OFF, False, False),
        (CHAT, False, False),
        (CALL + CHAT_OFF, False, True),
        (CALL + CHAT, False, False),
        (CHAT_OFF, False, False),
        (CALL + END + CHAT_OFF, False, False),
    ],
    ids=["in a call", "connecting", "no buttons", "idle", "chat open", "offline", "both buttons"],
)
async def test_call_checks_tell_a_call_from_none(
    app: WebApp, shown: str, active: bool, ended: bool
) -> None:
    await _show(app, shown)
    for check, holds in ((app.wait_for_active_call, active), (app.wait_for_call_ended, ended)):
        if holds:
            await check()
        else:
            with pytest.raises(AssertionError):
                await check()


async def test_dialog_and_text_checks_need_the_exact_dialog(app: WebApp) -> None:
    dialog = (
        "<div id=dialog><p>Call failed</p><p>Telepathy needs the microphone to call</p>"
        "<button onclick='dialog.remove()'>Close</button></div>"
    )
    await _show(app, dialog)
    with pytest.raises(AssertionError):
        await app.close_dialog("Call", "Telepathy needs the microphone")
    with pytest.raises(AssertionError):
        await app.close_dialog("Call failed", "The connection timed out")
    assert await app.page.locator("#dialog").count() == 1
    await app.close_dialog("Call failed", "Telepathy needs the microphone")
    assert await app.page.locator("#dialog").count() == 0

    for check in (
        app.expect_chat("Hej Tomás"),
        app.wait_until_online(),
        app.wait_for_call_from("Tomás"),
    ):
        with pytest.raises(AssertionError):
            await check
    pressed = "document.title = this.textContent"
    await _show(
        app,
        "<p>Accept call from Tomás?</p>"
        f'<button onclick="{pressed}">Accept</button><button onclick="{pressed}">Deny</button>',
    )
    await app.accept_call_from("Tomás")
    assert await app.page.title() == "Accept"
    await app.decline_call_from("Tomás")
    assert await app.page.title() == "Deny"


async def test_peer_id_comes_from_the_clipboard(app: WebApp) -> None:
    peer_id = "0a" * 32
    settings = """
        <button onclick="this.remove(); opened.hidden = false">Settings</button>
        <div id=opened hidden>
          <button>Profiles</button><button onclick="opened.remove()">Close Settings</button>
          <button onclick="setTimeout(() => navigator.clipboard.writeText('COPIED'), 200)">Copy Peer ID</button>
        </div>
    """
    await app.page.evaluate("navigator.clipboard.writeText('')")
    await _show(app, settings.replace("COPIED", peer_id))
    assert await app.own_peer_id() == peer_id
    assert await app.page.locator("#opened").count() == 0, "the settings stayed open"

    await app.page.evaluate("navigator.clipboard.writeText('')")
    await _show(app, settings.replace("COPIED", peer_id[:-1]))
    with pytest.raises(AssertionError, match="unexpected peer ID"):
        await app.own_peer_id()


async def test_failed_sound_stops_that_sound_only(app: WebApp) -> None:
    await app.fail_sound("incoming")
    fetch = "name => fetch('/assets/sounds/' + name + '.sea').then(r => r.status, () => 'failed')"
    assert await app.page.evaluate(fetch, "incoming") == "failed"
    assert await app.page.evaluate(fetch, "outgoing") == 404


def test_test_network_replaces_the_public_one() -> None:
    settings = network_settings("http://127.0.0.1:3340", "http://127.0.0.1:8080/pkarr")
    assert settings == {
        "prefs_migrated_to_async_v1": True,
        "customRelaysEnabled": True,
        "relays": ["http://127.0.0.1:3340"],
        "customPkarrEnabled": True,
        "pkarrRelay": "http://127.0.0.1:8080/pkarr",
    }


@pytest.fixture
def pkarr() -> Iterator[tuple[Discovery, list[str], list[int]]]:
    """A PKARR server that gives these answers in turn, and repeats the last one."""
    asked: list[str] = []
    answers: list[int] = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            asked.append(self.path)
            self.send_response(answers.pop(0) if len(answers) > 1 else answers[0])
            self.end_headers()

        def log_message(self, *args) -> None:
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:

        class Local(Discovery):
            pkarr_relay = f"http://127.0.0.1:{server.server_port}/pkarr"

        threading.Thread(target=server.serve_forever, daemon=True).start()
        yield Local("127.0.0.1"), asked, answers
        server.shutdown()


async def test_pkarr_wait_ends_with_the_record_or_an_error(
    pkarr, monkeypatch: pytest.MonkeyPatch
) -> None:
    discovery, asked, answers = pkarr
    monkeypatch.setattr(peers, "PKARR_PUBLISH_TIMEOUT", 1.0)

    answers[:] = [404, 500, 200]
    await discovery.wait_for_pkarr_record("00" * 32)
    # z-base-32 writes 32 zero bytes as 52 times "y".
    assert asked == ["/pkarr/" + "y" * 52] * 3

    answers[:] = [404]
    with pytest.raises(AssertionError, match="was not published"):
        await discovery.wait_for_pkarr_record("00" * 32)

    class Unreachable(Discovery):
        pkarr_relay = "http://127.0.0.1:9/pkarr"

    with pytest.raises(AssertionError, match="was not published"):
        await Unreachable("127.0.0.1").wait_for_pkarr_record("00" * 32)


async def test_refused_command_fails_the_test_that_sent_it() -> None:
    class Process:
        async def send(self, command: dict) -> dict:
            self.sent = command
            return {"kind": "ack", "ok": command["cmd"] != "start_call"}

    process = Process()
    peer = NativePeer("tomas-cli", process, "00" * 32, "")
    assert (await peer.command("set_muted", value=True))["ok"] is True
    assert process.sent == {"cmd": "set_muted", "args": {"value": True}}
    with pytest.raises(AssertionError, match="tomas-cli: start_call failed"):
        await peer.command("start_call", contact_id="browser")


def test_new_identity_can_sort_on_either_side_of_the_other_peer() -> None:
    secret, peer_id = new_identity()
    key = Ed25519PrivateKey.from_private_bytes(base64.b64decode(secret))
    assert key.public_key().public_bytes_raw().hex() == peer_id
    limit = "20" + "0" * 62
    assert all(new_identity(sorts_before=limit)[1] < limit for _ in range(20))
    assert all(new_identity(sorts_after=limit)[1] > limit for _ in range(20))
    with pytest.raises(ValueError):
        new_identity(sorts_before=limit, sorts_after=limit)


APP = """<!DOCTYPE html><meta charset=utf-8><body><script>
const placeholder = document.createElement('flt-semantics-placeholder');
placeholder.addEventListener('click', () => {
  if (location.search === '?never') return;
  const host = document.createElement('flt-semantics-host');
  host.innerHTML = '<button>Agree and continue</button>';
  host.firstChild.addEventListener('click', () => {
    host.innerHTML = "<div role=img aria-label='Manager active icon'>on</div>";
  });
  document.body.append(host);
});
document.body.append(placeholder);
console.log('app started: ' + localStorage.getItem('relays'));
</script>"""

SESSION_TESTS = """
import urllib.request

import pytest

import web_app

web_app.APP_START_TIMEOUT_MS = 3_000


async def test_passes(open_app, web_url):
    app = await open_app("ingrid-browser")
    # The settings are only seeded once, so what the app stores later survives a reload.
    await app.page.evaluate("localStorage.setItem('relays', JSON.stringify(['changed']))")
    await app.page.reload()
    assert await app.page.evaluate("localStorage.getItem('relays')") == '["changed"]'
    headers = urllib.request.urlopen(web_url).headers
    assert headers["Cross-Origin-Opener-Policy"] == "same-origin"
    policy = headers["Content-Security-Policy"].split("; ")
    assert any(
        rule.startswith("connect-src 'self' http://127.0.0.7:8080 http://127.0.0.7:3340 ws://127.0.0.7:3340")
        for rule in policy
    ), policy


async def test_profiles_are_separate(open_app):
    ingrid, kenji = await open_app("ingrid-browser"), await open_app("kenji-browser")
    await ingrid.page.evaluate("localStorage.setItem('name', 'Ingrid')")
    assert await kenji.page.evaluate("localStorage.getItem('name')") is None


async def test_page_error(open_app):
    app = await open_app("ingrid-browser")
    await app.page.evaluate("setTimeout(() => { throw new Error('unreachable'); })")
    await app.page.wait_for_timeout(200)


async def test_fails(open_app):
    await open_app("ingrid-browser")
    raise AssertionError("never heard Kenji")


async def test_app_never_starts(open_app, monkeypatch):
    monkeypatch.setattr(web_app.WebApp, "launch", web_app.WebApp.launch)
    import conftest

    original = web_app.WebApp.launch.__func__

    async def launch(cls, name, context, url, settings, **options):
        return await original(cls, name, context, url + "?never", settings, **options)

    monkeypatch.setattr(web_app.WebApp, "launch", classmethod(launch))
    await open_app("ingrid-browser")
"""


def _session(folder: Path, build: Path) -> subprocess.CompletedProcess[str]:
    tests = folder / "session"
    tests.mkdir()
    (tests / "test_session.py").write_text(SESSION_TESTS, encoding="utf-8")
    loader = (
        "import importlib.util\n"
        f"spec = importlib.util.spec_from_file_location('c', {str(BROWSER_TEST_ROOT / 'conftest.py')!r})\n"
        "module = importlib.util.module_from_spec(spec)\n"
        "spec.loader.exec_module(module)\n"
        "globals().update({k: v for k, v in vars(module).items() if not k.startswith('__')})\n"
    )
    (tests / "conftest.py").write_text(loader, encoding="utf-8")
    environment = {name: value for name, value in os.environ.items() if not name.startswith("PYTEST_")}
    return subprocess.run(
        [
            sys.executable, "-m", "pytest", "-c", str(BROWSER_TEST_ROOT / "pytest.ini"),
            "--rootdir", str(tests), "-p", "no:cacheprovider", "--web-build", str(build),
            "--artifacts-dir", str(folder / "artifacts"), "-rA", str(tests),
        ],
        cwd=tests,
        env=environment
        | {"PYTHONPATH": str(BROWSER_TEST_ROOT), "TELEPATHY_DISCOVERY_HOST": "127.0.0.7"},
        capture_output=True,
        text=True,
        timeout=200,
    )  # fmt: skip


async def test_fixtures_report_a_failure_and_keep_the_page(tmp_path: Path) -> None:
    build = tmp_path / "web"
    (build / "pkg").mkdir(parents=True)
    (build / "pkg" / "telepathy_core_bg.wasm").touch()
    (build / "index.html").write_text(APP, encoding="utf-8")
    (build / "_headers").write_text(
        "/*\n  Cross-Origin-Opener-Policy: same-origin\n"
        "  Content-Security-Policy: script-src 'unsafe-inline' 'unsafe-eval'; connect-src 'self'\n",
        encoding="utf-8",
    )

    result = await asyncio.to_thread(_session, tmp_path, build)

    output = result.stdout + result.stderr
    reported = set(re.findall(r"^(PASSED|FAILED|ERROR) \S+::(\w+)", output, re.MULTILINE))
    assert reported == {
        ("PASSED", "test_passes"),
        ("PASSED", "test_profiles_are_separate"),
        # Its own assertions passed.
        ("PASSED", "test_page_error"),
        ("ERROR", "test_page_error"),
        ("FAILED", "test_fails"),
        ("FAILED", "test_app_never_starts"),
    }, output
    assert "uncaught browser errors" in output and "Error: unreachable" in output
    kept = {
        re.search(r"(test_\w+?)__", folder.name)[1]: {
            path.name: path for path in folder.iterdir()
        }
        for folder in (tmp_path / "artifacts").iterdir()
    }
    assert {name.split("test_session.py__")[-1]: set(files) for name, files in kept.items()} == {
        "test_page_error": {"ingrid-browser-console.log"},
        "test_fails": {
            "ingrid-browser.png", "ingrid-browser-semantics.yaml", "ingrid-browser-console.log",
        },
        "test_app_never_starts": {
            "ingrid-browser.png", "ingrid-browser-capture-error.txt", "ingrid-browser-console.log",
        },
    }, output  # fmt: skip
    assert "[pageerror]" in kept["test_page_error"]["ingrid-browser-console.log"].read_text()
    console = kept["test_fails"]["ingrid-browser-console.log"].read_text()
    assert '[log] app started: ["http://127.0.0.7:3340"]' in console
    assert "Manager active icon" in kept["test_fails"]["ingrid-browser-semantics.yaml"].read_text()


@pytest.mark.parametrize(
    ("headers", "problem"),
    [
        (None, "is not a web build"),
        ("/other\n  A: b\n", "Expected a single /* rule"),
        ("/*\n  A: b\n/extra\n", "Expected a single /* rule"),
        ("/*\n  Content-Security-Policy: default-src 'self'\n", "no connect-src 'self' to extend"),
    ],
    ids=["no build", "another scope", "two scopes", "no connect-src"],
)
async def test_build_that_cannot_be_served_as_in_production_is_refused(
    tmp_path: Path, headers: str | None, problem: str
) -> None:
    build = tmp_path / "web"
    (build / "pkg").mkdir(parents=True)
    if headers is not None:
        (build / "pkg" / "telepathy_core_bg.wasm").touch()
        (build / "_headers").write_text(headers, encoding="utf-8")

    result = await asyncio.to_thread(_session, tmp_path, build)

    assert result.returncode != 0
    assert problem in result.stdout + result.stderr
    assert "passed" not in result.stdout
