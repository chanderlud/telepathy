"""The sounds of the web build, which answer a press without waiting for the server."""

from __future__ import annotations

import pytest

UI_TIMEOUT_MS = 15_000


@pytest.mark.parametrize("button", ["Mute microphone", "Deafen"])
async def test_a_sound_plays_without_a_request(open_app, button: str) -> None:
    app = await open_app("ingrid-browser")
    await app.wait_for_short_sounds()
    requests: list[str] = []
    app.context.on("request", lambda request: requests.append(request.url))

    await app.expect_sound(app.page.get_by_role("button", name=button, exact=True).click)

    waited_for = [url for url in requests if url.endswith((".sea", "/telepathy_core.js"))]
    assert waited_for == []
