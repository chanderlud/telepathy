"""Terms acceptance gates network activity in the browser app."""

import re

from playwright.async_api import expect

from peers import new_identity
from web_app import APP_START_TIMEOUT_MS


async def test_saved_contacts_stay_offline_until_agreement(open_app, web_url, discovery):
    app = await open_app("terms-browser")
    _, contact_peer_id = new_identity()
    await app.add_contact("Tomás Ortega", contact_peer_id)

    # Simulate an upgrade from a version that had contacts but no terms screen.
    page = app.page
    await page.evaluate("localStorage.removeItem('termsAcceptance')")
    # Stop the old manager on the same origin before observing the next launch.
    await page.goto(f"{web_url}manifest.json")
    traffic: list[str] = []
    page.on("request", lambda request: traffic.append(request.url))
    page.on("websocket", lambda socket: traffic.append(socket.url))
    await page.goto(web_url)
    await app.enable_semantics()
    agree = page.get_by_role("button", name="Agree and continue")
    await expect(agree).to_be_visible(timeout=APP_START_TIMEOUT_MS)
    for label, path in [("Terms of Service", "/terms"), ("Privacy Policy", "/privacy/policy")]:
        await expect(page.get_by_role("link", name=label)).to_have_attribute(
            "href", f"https://telepathy.nexus{path}"
        )
    blocked = (*discovery.connect_sources(), "https://api.github.com/")
    assert not [url for url in traffic if url.startswith(blocked)]
    await expect(page.get_by_role("img", name="Manager active icon")).to_have_count(0)

    await agree.click()
    await app.wait_for_manager_active()
    await expect(page.get_by_role("button", name=re.compile("^Tomás Ortega"))).to_be_visible()
    await page.reload()
    await app.enable_semantics()
    await app.wait_for_manager_active()
    await expect(agree).to_have_count(0)
