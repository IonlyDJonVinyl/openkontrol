"""Exercise route-draft migration, persistence, and recovery in the built frontend."""

import argparse
import json
import mimetypes
from pathlib import Path

from playwright.sync_api import expect, sync_playwright


ORIGIN = "http://127.0.0.1:12345"


def main(executable):
    dist = Path(__file__).resolve().parents[1] / "openkontrol-ui" / "dist"
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=executable)
        page = browser.new_page()

        def static_assets(route):
            url = route.request.url
            asset = dist / (url.removeprefix(f"{ORIGIN}/") or "index.html")
            if url.startswith(f"{ORIGIN}/") and asset.is_file():
                route.fulfill(path=str(asset), content_type=mimetypes.guess_type(asset)[0])
            else:
                route.abort()

        page.route("**/*", static_assets)
        page.goto(f"{ORIGIN}/#routing")
        editor = page.get_by_role("region", name="Graph Studio")
        expect(editor.get_by_role("complementary", name="Active routes")).to_be_visible()

        def open_draft(identifier):
            project = {"version": 2, "id": identifier, "edges": [], "nodes": []}
            editor.locator("input[type=file]").set_input_files({
                "name": f"{identifier}.json", "mimeType": "application/json",
                "buffer": json.dumps(project).encode(),
            })
            page.wait_for_function("""id => [0, 1].some(slot =>
                JSON.parse(localStorage.getItem('openkontrol.studio-draft.' + slot))?.draft?.document?.id === id)
                """, arg=identifier)

        open_draft("first")
        page.get_by_role("button", name="Live", exact=True).click()
        expect(editor).to_have_count(0)
        page.get_by_role("button", name="Graph Studio", exact=True).click()
        open_draft("second")
        page.reload()
        expect(editor).to_be_visible()
        page.evaluate("""() => {
          const keys = [0, 1].map(slot => 'openkontrol.studio-draft.' + slot);
          keys.sort((a, b) => JSON.parse(localStorage.getItem(b)).revision - JSON.parse(localStorage.getItem(a)).revision);
          localStorage.setItem(keys[0], '{"version":1,');
        }""")
        page.reload()
        expect(editor.get_by_text("Recovered the last readable draft.")).to_be_visible()
        editor.get_by_role("button", name="Project", exact=True).click()
        with page.expect_download() as result:
            editor.get_by_role("button", name="Save project").click()
        assert json.loads(result.value.path().read_text())["document"]["id"] == "first"
        print("PASS old URL redirect, draft autosave, navigation, and corrupt-slot recovery")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--chromium")
    main(parser.parse_args().chromium)
