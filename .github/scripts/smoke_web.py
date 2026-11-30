"""Serve a Flutter web build with its Cloudflare Pages headers and launch Chrome."""

import argparse
import functools
import http.server
import pathlib
import shutil
import threading

from playwright.sync_api import Error, sync_playwright


def check_startup(directory, chrome):
    scope, *lines = (directory / "_headers").read_text().strip().splitlines()
    if scope != "/*" or any(not line.startswith("  ") for line in lines):
        raise ValueError("Expected a single /* rule in the Pages _headers file")
    headers = [line.strip().split(": ", 1) for line in lines]

    class PagesHandler(http.server.SimpleHTTPRequestHandler):
        def end_headers(self):
            for name, value in headers:
                self.send_header(name, value)
            super().end_headers()

    handler = functools.partial(PagesHandler, directory=directory)
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            open_in_chrome(f"http://127.0.0.1:{server.server_port}", chrome)
        finally:
            server.shutdown()
            thread.join()


def open_in_chrome(url, chrome):
    executable = shutil.which(chrome)
    if executable is None:
        raise SystemExit(f"Chrome executable not found: {chrome}")
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            executable_path=executable,
            args=[
                "--enable-unsafe-swiftshader",
                "--use-fake-device-for-media-stream",
                "--use-fake-ui-for-media-stream",
            ],
        )
        page = browser.new_page(permissions=["microphone"])
        errors = []
        violations = []

        def collect_console(message):
            if message.type == "error" and "Content Security Policy" in message.text:
                violations.append(message.text)

        page.on("console", collect_console)
        page.on("pageerror", lambda error: errors.append(str(error)))
        try:
            page.goto(url, wait_until="domcontentloaded")
            page.locator("flutter-view").wait_for(state="attached")
            page.locator("#telepathy-loader").wait_for(state="detached")
        except Error as error:
            details = "\n".join([str(error), *violations, *errors])
            raise SystemExit(f"Telepathy startup failed.\n{details}") from error
        finally:
            browser.close()
        if violations:
            raise SystemExit("\n".join(violations))
        for error in errors:
            print(f"Browser error: {error}")

    print("Flutter rendered its first frame and removed the startup spinner.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=pathlib.Path)
    parser.add_argument("--chrome", default="google-chrome")
    args = parser.parse_args()
    check_startup(args.directory, args.chrome)
