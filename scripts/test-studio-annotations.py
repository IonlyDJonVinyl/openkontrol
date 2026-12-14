"""Check Graph Studio visual annotations through the production-built UI."""

import argparse
import json
import mimetypes
from pathlib import Path

from playwright.sync_api import expect, sync_playwright


def run(dist, executable):
    origin = "http://127.0.0.1:12345/"
    graph = {
        "version": 2, "id": "annotations-acceptance",
        "nodes": [
            {"id": "source", "kind": "input_number", "params": {}},
            {"id": "next", "kind": "add", "params": {}},
        ],
        "edges": [],
    }
    project = {"document": graph, "layout": {"source": {"x": 45, "y": 80}, "next": {"x": 350, "y": 80}}}
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=executable)
        page = browser.new_page(viewport={"width": 1540, "height": 950}, accept_downloads=True)

        def asset(route):
            name = route.request.url.removeprefix(origin)
            path = (dist / (name or "index.html")).resolve()
            if route.request.url.startswith(origin) and path.is_relative_to(dist) and path.is_file():
                route.fulfill(path=path, content_type=mimetypes.guess_type(path)[0] or "application/octet-stream")
            else:
                route.abort()

        page.route("**/*", asset)
        page.goto(origin + "#live")
        page.get_by_role("button", name="Graph Studio", exact=True).click()
        studio = page.get_by_role("region", name="Graph Studio")

        def open_project(value):
            studio.locator('input[type="file"]').set_input_files({
                "name": "annotations.json", "mimeType": "application/json",
                "buffer": json.dumps(value).encode(),
            })
            expect(studio.get_by_text("Opened annotations.json")).to_be_visible()

        def save():
            studio.get_by_role("button", name="Project", exact=True).click()
            with page.expect_download() as result:
                studio.get_by_role("button", name="Save project").click()
            studio.get_by_role("button", name="Close project panel").click()
            output = result.value.path().read_bytes()
            assert output
            return json.loads(output)

        def drag(locator, delta_x, delta_y):
            locator.scroll_into_view_if_needed()
            box = locator.bounding_box()
            x = box["x"] + box["width"] / 2
            y = box["y"] + box["height"] / 2
            page.mouse.move(x, y)
            page.mouse.down()
            page.mouse.move(x + delta_x, y + delta_y, steps=8)
            page.mouse.up()

        open_project(project)
        studio.get_by_role("button", name="input_number", exact=True).click()
        studio.get_by_role("button", name="add", exact=True).click(modifiers=["Shift"])
        studio.get_by_role("button", name="New frame").click()
        studio.get_by_role("textbox", name="Frame title").fill("Timing pair")
        drag(studio.get_by_role("button", name="Move Timing pair", exact=True), 46, 54)
        assert save()["layout"] == {"source": {"x": 91, "y": 134}, "next": {"x": 396, "y": 134}}
        studio.get_by_role("button", name="Undo", exact=True).click()
        assert save()["layout"] == project["layout"]
        studio.get_by_role("button", name="Redo", exact=True).click()
        studio.get_by_role("button", name="input_number", exact=True).click()
        studio.get_by_role("button", name="add", exact=True).click(modifiers=["Shift"])
        studio.get_by_label("Graph canvas", exact=True).press("Control+d")
        copy = save()
        copy_ids = {node["id"] for node in copy["document"]["nodes"]} - {"source", "next"}
        assert len(copy_ids) == 2
        assert set(copy["annotations"]["frames"][1]["nodes"]) == copy_ids
        studio.get_by_role("button", name="Undo", exact=True).click()

        page.locator('[aria-label="Graph canvas"]').press("Escape")
        studio.get_by_role("button", name="New comment").click()
        comment = studio.get_by_role("textbox", name="Comment text")
        comment.fill("Send only from the timing source.")
        drag(studio.get_by_role("button", name="Comment", exact=True), 22, 301)
        saved = save()
        assert saved["document"] == graph
        assert saved["annotations"]["frames"][0]["nodes"] == ["source", "next"]
        assert saved["annotations"]["frames"][0]["title"] == "Timing pair"
        assert saved["annotations"]["comments"][0]["position"] == {"x": 50, "y": 325}
        assert saved["annotations"]["comments"][0]["text"] == "Send only from the timing source."
        studio.get_by_role("button", name="Remove comment", exact=True).click()
        expect(comment).to_have_count(0)
        open_project(saved)
        expect(comment).to_have_value("Send only from the timing source.")
        assert save() == saved

        page.get_by_role("button", name="Live", exact=True).click()
        page.get_by_role("button", name="Graph Studio", exact=True).click()
        expect(comment).to_have_value("Send only from the timing source.")
        assert save() == saved
        distant = {
            "document": {"version": 2, "id": "large-canvas", "nodes": [
                {"id": "north", "kind": "number", "params": {"value": 1}},
                {"id": "south", "kind": "number", "params": {"value": 2}},
            ], "edges": []},
            "layout": {"north": {"x": -800000, "y": -600000}, "south": {"x": 800000, "y": 600000}},
        }
        open_project(distant)
        studio.get_by_role("button", name="Fit all", exact=True).click()
        canvas = studio.get_by_label("Graph canvas", exact=True).bounding_box()
        for node in studio.get_by_role("article", name="number", exact=True).all():
            bounds = node.bounding_box()
            assert canvas["x"] <= bounds["x"] <= canvas["x"] + canvas["width"], bounds
            assert canvas["y"] <= bounds["y"] <= canvas["y"] + canvas["height"], bounds
        print("PASS Studio frame grouping, movement, duplication, undo/redo, comment move, export/reopen, autosave")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--dist", type=Path, default=Path("openkontrol-ui/dist"))
    parser.add_argument("--browser")
    args = parser.parse_args()
    run(args.dist.resolve(), args.browser)


