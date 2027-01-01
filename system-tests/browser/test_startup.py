"""The page around the app: startup.js, index.html and the smoke check of a web build.

A few lines stand in for Flutter and for the Rust core.
"""

from __future__ import annotations

import asyncio
import shutil
import sys
from collections.abc import Callable
from pathlib import Path

import pytest
from playwright.async_api import Browser, Page, expect

from conftest import REPO_ROOT, pages_headers, serve_pages

WEB = REPO_ROOT / "web"
SMOKE_WEB = REPO_ROOT / ".github" / "scripts" / "smoke_web.py"

FIRST_FRAME = """
document.body.append(document.createElement('flutter-view'));
window.dispatchEvent(new Event('flutter-first-frame'));
"""
CORE = "let wasm_bindgen = async (options) => { window.loadedModule = String(options.module_or_path); };"
WORKER = """
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', event => event.waitUntil(clients.claim()));
"""


@pytest.fixture
def web_build(tmp_path: Path) -> Callable[..., Path]:
    def build(worker_version: str = "null", bootstrap: str = FIRST_FRAME) -> Path:
        folder = tmp_path / "web"
        (folder / "pkg").mkdir(parents=True)
        for name in ("_headers", "startup.js", "manifest.json", "favicon.ico"):
            shutil.copy(WEB / name, folder)
        shutil.copytree(WEB / "icons", folder / "icons")
        # What "flutter build web" fills in.
        page = (WEB / "index.html").read_text(encoding="utf-8")
        page = page.replace("$FLUTTER_BASE_HREF", "/")
        page = page.replace("{{flutter_service_worker_version}}", worker_version)
        (folder / "index.html").write_text(page, encoding="utf-8")
        (folder / "flutter_bootstrap.js").write_text(bootstrap, encoding="utf-8")
        (folder / "flutter_service_worker.js").write_text(WORKER, encoding="utf-8")
        (folder / "pkg" / "telepathy_core.js").write_text(CORE, encoding="utf-8")
        return folder

    return build


def _serve(folder: Path):
    return serve_pages(folder, pages_headers(folder / "_headers", []))


async def test_first_frame_removes_the_loader(browser: Browser, web_build) -> None:
    build = web_build(bootstrap="window.bootstrapped = true;")
    with _serve(build) as url:
        page = await browser.new_page()
        await page.goto(url)
        await page.wait_for_function("window.bootstrapped")
        await expect(page.get_by_role("status", name="Loading Telepathy")).to_be_visible()

        await page.evaluate("window.dispatchEvent(new Event('flutter-first-frame'))")

        await expect(page.locator("#telepathy-loader")).to_have_count(0)


async def test_core_loads_from_the_folder_of_the_app(browser: Browser, web_build) -> None:
    build = web_build()
    with _serve(build) as url:
        page = await browser.new_page()
        await page.goto(url)

        await page.evaluate("initializeTelepathyWasm()")

        assert await page.evaluate("loadedModule") == f"{url}pkg/telepathy_core_bg.wasm"
        assert await page.evaluate("typeof window.wasm_bindgen") == "function"


async def test_core_that_cannot_be_loaded_is_reported(browser: Browser, web_build) -> None:
    build = web_build()
    (build / "pkg" / "telepathy_core.js").unlink()
    with _serve(build) as url:
        page = await browser.new_page()
        await page.goto(url)

        error = await page.evaluate("initializeTelepathyWasm().catch(error => error.message)")

        assert error == f"Failed to load {url}pkg/telepathy_core.js"


@pytest.mark.parametrize("last_page", ["about:blank", None], ids=["another page", "closed tab"])
async def test_tasks_of_the_core_finish_before_the_page_goes(
    browser: Browser, web_build, last_page: str | None
) -> None:
    """The core's tasks wake each other through Atomics.waitAsync, as this chain does."""
    with _serve(web_build()) as url:
        context = await browser.new_context()
        page = await context.new_page()
        await page.goto(url)
        await page.evaluate(
            """() => {
                const cells = new Int32Array(new SharedArrayBuffer(4 * 200));
                const wake = task => { Atomics.store(cells, task, 1); Atomics.notify(cells, task); };
                for (let task = 0; task < 200; task++) {
                    Atomics.waitAsync(cells, task, 0).value.then(() => {
                        localStorage.setItem('finished', task + 1);
                        if (task + 1 < 200) wake(task + 1);
                    });
                }
                onTelepathyPageExit(() => wake(0));
            }"""
        )

        if last_page is None:
            async with page.expect_event("close"):
                await page.close(run_before_unload=True)
        else:
            await page.goto(last_page)

        page = await context.new_page()
        await page.goto(url)
        assert await page.evaluate("localStorage.getItem('finished')") == "200"


async def _bootstrap_urls(page: Page, url: str) -> list[str]:
    requested: list[str] = []
    page.on(
        "request",
        lambda request: requested.append(request.url.removeprefix(url))
        if "flutter_bootstrap" in request.url
        else None,
    )
    await page.goto(url)
    await expect(page.locator("flutter-view")).to_be_attached()
    return requested


@pytest.mark.parametrize(
    ("built", "installed", "bootstrap"),
    [
        ('"1700000002" /* deprecated */', "1700000001", "flutter_bootstrap.js?v=1700000002"),
        ('"1700000002" /* deprecated */', "1700000002", "flutter_bootstrap.js"),
        ('"1700000002"', None, "flutter_bootstrap.js"),
        ("null /* deprecated */", "1700000001", "flutter_bootstrap.js"),
    ],
    ids=["older worker", "same worker", "no worker", "build without a version"],
)
async def test_an_older_service_worker_cannot_serve_its_old_bootstrap(
    browser: Browser, web_build, built: str, installed: str | None, bootstrap: str
) -> None:
    build = web_build(worker_version=built)
    with _serve(build) as url:
        page = await browser.new_page()
        if installed is not None:
            await page.goto(url)
            await page.evaluate(
                """async version => {
                    const controlled = new Promise(resolve =>
                        navigator.serviceWorker.addEventListener('controllerchange', resolve));
                    await navigator.serviceWorker.register('flutter_service_worker.js?v=' + version);
                    await controlled;
                }""",
                installed,
            )

        assert await _bootstrap_urls(page, url) == [bootstrap]


async def _smoke(build: Path, chrome: str) -> tuple[int, str]:
    process = await asyncio.create_subprocess_exec(
        sys.executable, str(SMOKE_WEB), str(build), "--chrome", chrome,
        stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT,
    )  # fmt: skip
    output, _ = await process.communicate()
    return process.returncode, output.decode()


@pytest.mark.parametrize(
    ("bootstrap", "status", "said"),
    [
        (FIRST_FRAME, 0, "removed the startup spinner"),
        (FIRST_FRAME + "throw new Error('no audio');", 0, "Browser error: no audio"),
        (FIRST_FRAME + "console.error('no audio');", 0, "removed the startup spinner"),
        (
            "const script = document.createElement('script');"
            "script.src = 'https://fonts.example.com/font.js';"
            f"document.head.append(script);{FIRST_FRAME}",
            1,
            "Content Security Policy",
        ),
        ("throw new Error('core trapped');", 1, "core trapped"),
        ("document.body.append(document.createElement('flutter-view'));", 1, "telepathy-loader"),
    ],
    ids=[
        "starts",
        "error after the start",
        "console error",
        "forbidden source",
        "no view",
        "no first frame",
    ],
)
async def test_smoke_check_tells_a_build_that_starts_from_one_that_does_not(
    browser: Browser, web_build, bootstrap: str, status: int, said: str
) -> None:
    result, output = await _smoke(
        web_build(bootstrap=bootstrap), browser.browser_type.executable_path
    )

    assert result == status, output
    assert said in output


async def test_smoke_check_names_a_missing_browser(web_build) -> None:
    status, output = await _smoke(web_build(), "no-such-chrome")
    assert (status, output.strip()) == (1, "Chrome executable not found: no-such-chrome")


async def test_smoke_check_refuses_headers_with_a_second_rule(web_build) -> None:
    build = web_build()
    with (build / "_headers").open("a", encoding="utf-8") as headers:
        headers.write("/assets/*\n  Cache-Control: no-store\n")

    status, output = await _smoke(build, "no-such-chrome")

    assert status == 1
    assert "Expected a single /* rule" in output
