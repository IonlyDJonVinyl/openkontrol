"""Exercise graph editing against the built frontend using Python Playwright."""

import argparse
import json
import mimetypes
from pathlib import Path

from playwright.sync_api import expect, sync_playwright


def run(dist, executable):
    origin = "http://127.0.0.1:12345/"
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=executable)
        page = browser.new_page(viewport={"width": 1540, "height": 970})

        def asset(route):
            name = route.request.url.removeprefix(origin)
            path = (dist / (name or "index.html")).resolve()
            if route.request.url.startswith(origin) and path.is_relative_to(dist) and path.is_file():
                route.fulfill(path=path, content_type=mimetypes.guess_type(path)[0] or "application/octet-stream")
            else:
                route.abort()

        page.route("**/*", asset)
        page.goto(origin + "#studio")
        view = page.get_by_role("region", name="Graph Studio")
        view.get_by_role("button", name="Quick Setup", exact=True).click()
        setup = view.get_by_role("complementary", name="Quick Setup")
        setup.get_by_role("button", name="Deck OSC transport", exact=False).click()
        setup.get_by_label("Receiver IPv4").fill("127.0.0.1")
        setup.get_by_label("UDP port", exact=True).fill("9200")
        setup.get_by_label("Reserve IPv4 (optional)", exact=True).fill("127.0.0.1")
        setup.get_by_label("Reserve UDP port", exact=True).fill("9201")
        setup.get_by_label("Require verified on-air").check()
        setup.get_by_role("button", name="Add to graph", exact=True).click()
        expect(view.get_by_role("region", name="Deck OSC transport")).to_be_visible()
        view.get_by_role("button", name="Project", exact=True).click()
        with page.expect_download() as handle:
            view.get_by_role("button", name="Save project").click()
        draft = json.loads(handle.value.path().read_text(encoding="utf-8"))
        node, = draft["document"]["nodes"]
        assert node["kind"] == "osc_out_deck_link"
        assert node["params"] == {"host": "127.0.0.1", "port": 9200, "deck": 1,
                                  "on_air": True, "reserve_host": "127.0.0.1", "reserve_port": 9201}
        assert draft["annotations"]["frames"][0]["nodes"] == [node["id"]]
        print("PASS deck OSC reserve and on-air settings are represented in the editable graph")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--dist", type=Path, default=Path("openkontrol-ui/dist"))
    parser.add_argument("--browser")
    args = parser.parse_args()
    run(args.dist.resolve(), args.browser)

