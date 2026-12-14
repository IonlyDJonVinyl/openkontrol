"""Windows acceptance test. Requires Playwright and the physical Teensy capture.

Build the frontend, then build the debug desktop with TAURI_CONFIG set to
{"tauri":{"bundle":{"identifier":"com.openkontrol.routingacceptance"}}}.
The instance uses temporary configuration and sends test traffic over loopback.
"""

import argparse
from bisect import bisect_right
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import time
from threading import Event, Thread
from urllib.request import urlopen
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright


def captured_packets(path):
    data = path.read_bytes()
    endian = "<" if data[:4] in (b"\xd4\xc3\xb2\xa1", b"\x4d\x3c\xb2\xa1") else ">"
    assert struct.unpack_from(endian + "I", data, 20)[0] == 1, "Expected Ethernet PCAP"
    position = 24
    while position < len(data):
        size = struct.unpack_from(endian + "I", data, position + 8)[0]
        frame = data[position + 16:position + 16 + size]
        position += 16 + size
        if frame[12:14] != b"\x08\x00" or len(frame) < 42 or frame[23] != 17:
            continue
        udp = 14 + (frame[14] & 15) * 4
        _, port, length = struct.unpack_from("!HHH", frame, udp)
        if port in (50000, 50002, 50004, 50005):
            yield port, frame[udp + 8:udp + length]


def receive_play(receiver, deck, expected, timeout=3):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        receiver.settimeout(max(0.01, until - time.monotonic()))
        try:
            packet = receiver.recv(2048)
        except socket.timeout:
            break
        if packet.split(b"\0", 1)[0] == f"/cdj/{deck}/play".encode():
            assert expected is not None, f"Unexpected play packet: {packet!r}"
            assert struct.unpack("!i", packet[-4:])[0] == expected, packet
            return
    assert expected is None, f"Missing deck {deck} play={expected}"


def expect_silence(receiver, timeout=0.25):
    receiver.settimeout(timeout)
    try:
        packet = receiver.recv(2048)
    except socket.timeout:
        return
    raise AssertionError(f"Unexpected OSC packet: {packet!r}")


def studio_interactions(page, workspace):
    canvas = workspace.get_by_label("Graph canvas", exact=True)
    desktop_keys = page.evaluate("""() => ["F12", "F5"].every(key => {
      const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
      document.dispatchEvent(event);
      return event.defaultPrevented;
    })""")
    assert desktop_keys, "Production frontend did not suppress browser shortcuts"
    default_menu = page.evaluate("""() => {
      const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
      document.querySelector('nav').dispatchEvent(event);
      return event.defaultPrevented;
    }""")
    assert default_menu, "Production frontend did not suppress the browser context menu"
    surface = canvas.bounding_box()
    bounds = workspace.bounding_box()
    assert surface["height"] / bounds["height"] > 0.8, (surface, bounds)

    def point(x, y):
        return surface["x"] + x, surface["y"] + y

    def choose(dialog, query, label):
        menu = page.get_by_role("dialog", name=dialog, exact=True)
        menu.get_by_role("textbox", name="Search nodes").fill(query)
        menu.locator(".studio-menu-list").get_by_text(label, exact=True).click()
        expect(menu).to_have_count(0)

    page.mouse.move(*point(60, 60))
    page.keyboard.press("Shift+a")
    add_menu = page.get_by_role("dialog", name="Add node", exact=True)
    expect(add_menu).to_be_visible()
    add_menu.get_by_role("button", name="Utility", exact=True).hover()
    expect(add_menu.locator(".studio-menu-list").get_by_text("Number", exact=True)).to_be_visible()
    page.keyboard.press("Escape")

    compact = page.get_by_role("button", name="Collapse navigation")
    zoom = canvas.locator("..").get_by_label("Canvas zoom").inner_text()
    compact.click()
    expect(page.get_by_role("button", name="Expand navigation")).to_be_visible()
    page.wait_for_function("(width) => document.querySelector('.graph-surface').clientWidth > width + 70", arg=surface["width"])
    assert canvas.locator("..").get_by_label("Canvas zoom").inner_text() == zoom
    page.get_by_role("button", name="Expand navigation").click()
    page.wait_for_function("(width) => Math.abs(document.querySelector('.graph-surface').clientWidth - width) <= 2", arg=surface["width"])
    surface = canvas.bounding_box()
    page.evaluate("""window.suppressTestContext = event => event.stopImmediatePropagation();
        window.addEventListener('contextmenu', window.suppressTestContext, true)""")
    page.mouse.click(*point(60, 60), button="right")
    choose("Add node", "number", "Number")
    page.evaluate("window.removeEventListener('contextmenu', window.suppressTestContext, true)")
    number = workspace.get_by_role("article", name="Number", exact=True)
    original = number.bounding_box()
    assert abs(original["x"] - point(60, 60)[0]) < 5, original
    number.get_by_role("button", name="Number", exact=True).click(button="right")
    page.get_by_role("menuitem", name="Rename").click()
    page.get_by_role("textbox", name="Node name").fill("Carrier")
    page.get_by_role("dialog", name="Rename node").get_by_role("button", name="Rename").click()

    source = workspace.get_by_role("button", name="Number output out").bounding_box()
    page.mouse.move(source["x"] + source["width"] / 2, source["y"] + source["height"] / 2)
    page.mouse.down()
    page.mouse.move(*point(435, 60), steps=8)
    page.mouse.up()
    choose("Connect to node", "clamp", "Clamp")
    expect(workspace.get_by_text("Graph validated.")).to_be_visible()
    clamp = workspace.get_by_role("article", name="Clamp", exact=True)
    destination = clamp.bounding_box()
    midpoint = ((original["x"] + original["width"] + destination["x"]) / 2,
                (original["y"] + destination["y"]) / 2 + 144)
    page.mouse.click(*midpoint, button="right")
    page.get_by_role("menuitem", name="Insert node").click()
    choose("Insert node", "monitor number", "Monitor number")
    expect(workspace.get_by_role("article", name="Monitor number", exact=True)).to_have_count(1)
    expect(workspace.get_by_text("Graph validated.")).to_be_visible()

    clamp.get_by_role("button", name="Clamp", exact=True).click(button="right")
    page.get_by_role("menuitem", name="Bypass").click()
    expect(clamp.get_by_label("Bypassed")).to_be_visible()
    workspace.get_by_role("button", name="Undo", exact=True).click()
    expect(clamp.get_by_label("Bypassed")).to_have_count(0)

    page.mouse.move(*point(80, 310))
    canvas.press("Shift+A")
    choose("Add node", "trigger cooldown", "Trigger cooldown")
    expect(workspace.get_by_role("article", name="Trigger cooldown")).to_have_count(1)
    print("PASS full-height workspace, cursor placement, Shift+A, node rename, socket drop, wire insertion and bypass")


def studio_acceptance(page, packets, sender, receiver):
    page.evaluate("location.hash = 'routing'")
    page.get_by_role("button", name="Graph Studio").click()
    workspace = page.get_by_role("region", name="Graph Studio")
    add = workspace.get_by_role("button", name="Add node", exact=True)
    expect(add).to_be_enabled()
    studio_interactions(page, workspace)
    def node(identifier, kind, **params):
        return {"id": identifier, "kind": kind, "params": params}

    def edge(identifier, source, to, socket):
        return {"id": identifier, "from": {"node": source, "socket": "out"},
                "to": {"node": to, "socket": socket}}

    project = {
        "version": 2, "id": "teensy-studio",
        "nodes": [node("deck", "deck_bpm", deck=1), node("limit", "number", value=120),
                  node("compare", "greater"), node("sum", "add"),
                  node("fire", "input_trigger"), node("delay", "delay", duration_ms=80),
                  node("count", "counter"), node("beat", "deck_beat", deck=1),
                  node("beats", "counter"), node("artist", "teensy_artist", deck=1),
                  node("duration", "teensy_duration", deck=1), node("downbeat", "deck_downbeat", deck=1),
                  node("bars", "counter")],
        "edges": [edge("e1", "deck", "compare", "a"), edge("e2", "limit", "compare", "b"),
                  edge("e3", "deck", "sum", "a"), edge("e4", "limit", "sum", "b"),
                  edge("e5", "fire", "delay", "trigger"), edge("e6", "delay", "count", "trigger"),
                  edge("e7", "beat", "beats", "trigger"), edge("e8", "downbeat", "bars", "trigger")],
    }
    workspace.locator("input[type=file]").set_input_files({
        "name": "teensy-studio.json", "mimeType": "application/json",
        "buffer": json.dumps(project).encode(),
    })
    expect(workspace.get_by_text("Graph validated.")).to_be_visible()
    workspace.get_by_role("button", name="Project", exact=True).click()
    workspace.get_by_role("button", name="Save checkpoint").click()
    add.click()
    search = page.get_by_role("dialog", name="Add node", exact=True)
    search.get_by_role("textbox", name="Search nodes").fill("number")
    search.locator(".studio-menu-list").get_by_text("Number", exact=True).click()
    expect(workspace.get_by_role("article", name="Number", exact=True)).to_have_count(2)
    workspace.get_by_role("button", name="Undo", exact=True).click()
    expect(workspace.get_by_role("article", name="Number", exact=True)).to_have_count(1)
    workspace.get_by_role("button", name="Redo", exact=True).click()
    expect(workspace.get_by_role("article", name="Number", exact=True)).to_have_count(2)
    workspace.get_by_label("Checkpoint", exact=True).select_option("1")
    workspace.get_by_role("button", name="Restore checkpoint").click()
    workspace.get_by_role("button", name="Close project panel").click()
    expect(workspace.get_by_role("article", name="Number", exact=True)).to_have_count(1)
    workspace.get_by_role("article", name="Number", exact=True).get_by_role("button", name="Number", exact=True).click()
    workspace.get_by_role("button", name="Library", exact=True).click()
    workspace.get_by_text("Node presets", exact=True).click()
    workspace.get_by_label("Preset name").fill("Tempo limit")
    workspace.get_by_role("button", name="Save selected node preset").click()
    expect(workspace.get_by_text("Saved preset Tempo limit.")).to_be_visible()
    threshold = workspace.get_by_role("article", name="Number", exact=True).get_by_label("value")
    threshold.fill("131")
    expect(threshold).to_have_value("131")
    workspace.get_by_label("Preset", exact=True).select_option(label="Tempo limit")
    apply_preset = workspace.get_by_role("button", name="Apply preset")
    expect(apply_preset).to_be_enabled()
    apply_preset.click()
    expect(threshold).to_have_value("120")
    workspace.get_by_text("Module library", exact=True).click()
    workspace.get_by_label("Module name", exact=True).fill("Tempo threshold")
    workspace.get_by_role("button", name="Publish selected as module").click()
    workspace.get_by_role("button", name="Close library panel").click()
    expect(workspace.get_by_role("article", name="Tempo threshold · r1")).to_have_count(1)
    expect(workspace.get_by_text("Graph validated.")).to_be_visible()
    workspace.get_by_role("button", name="Run graph").click()
    expect(workspace.get_by_text("Running revision 1")).to_be_visible()
    expect(workspace.get_by_role("button", name="Pulse", exact=True)).to_be_enabled()
    workspace.get_by_role("button", name="Pulse", exact=True).click()

    def ipc(command, **arguments):
        return page.evaluate("""({cmd, arguments_}) => new Promise((resolve, reject) => {
          const callback = Math.floor(Math.random() * 1e9);
          const error = callback + 1e9;
          const cleanup = () => { delete window['_'+callback]; delete window['_'+error]; };
          window['_'+callback] = value => { cleanup(); resolve(value); };
          window['_'+error] = value => { cleanup(); reject(value); };
          window.__TAURI_IPC__({cmd, callback, error, ...arguments_});
        })""", {"cmd": command, "arguments_": arguments})

    def values_reach(values):
        for _ in range(60):
            state = ipc("studio_inspect")
            outputs = state["values"]
            if all(outputs.get(node, {}).get("out", {}).get("value") == value for node, value in values.items()):
                return state
            time.sleep(0.025)
        raise AssertionError(f"Missing studio values {values!r}; got {state!r}")

    values_reach({"count": 1})
    for port, payload in packets:
        if port == 50000:
            sender.sendto(payload, ("127.0.0.1", 32980))
    time.sleep(0.12)
    for port, payload in packets:
        if port in (50002, 50004, 50005):
            sender.sendto(payload, ("127.0.0.1", port))
            time.sleep(0.001)
    live = values_reach({"deck": 124, "compare": True, "sum": 244, "count": 1, "artist": "OpenKontrol", "duration": 300})
    assert live["values"]["beats"]["out"]["value"] > 0, live
    assert live["values"]["bars"]["out"]["value"] == 4, live
    expect(workspace.get_by_role("button", name="Deck BPM output out")).to_contain_text("124")
    expect(workspace.get_by_role("button", name="Tempo threshold · r1 output out_1")).to_contain_text("120")
    workspace.get_by_role("article", name="Tempo threshold · r1").get_by_role(
        "button", name="Tempo threshold · r1", exact=True).click()
    workspace.get_by_role("button", name="Library", exact=True).click()
    workspace.get_by_text("Module library", exact=True).click()
    workspace.get_by_role("button", name="Ungroup module").click()
    workspace.get_by_role("button", name="Close library panel").click()
    expect(workspace.get_by_role("article", name="Number", exact=True)).to_have_count(1)
    expect(workspace.get_by_text("Draft differs", exact=False)).to_be_visible()
    workspace.get_by_role("button", name="Undo", exact=True).click()
    expect(workspace.get_by_text("Running revision 1")).to_be_visible()
    expect_silence(receiver)
    page.evaluate("location.hash = 'show'")
    page.get_by_role("button", name="Arm show", exact=True).click()
    expect(page.get_by_role("button", name="Disarm show")).to_be_visible()
    page.evaluate("location.hash = 'routing'")
    page.get_by_role("button", name="Graph Studio").click()
    expect(workspace.get_by_role("button", name="Run graph")).to_be_disabled()
    try:
        ipc("studio_install", document=project, modules=[])
    except Exception as error:
        assert "Disarm the show" in str(error), error
    else:
        raise AssertionError("Runtime accepted graph replacement while armed")
    assert ipc("studio_inspect")["generation"] == 1
    expect_silence(receiver)
    page.evaluate("location.hash = 'show'")
    page.get_by_role("button", name="Disarm show").click()
    expect(page.get_by_role("button", name="Arm show", exact=True)).to_be_visible()
    page.evaluate("location.hash = 'routing'")
    page.get_by_role("button", name="Graph Studio").click()
    expect(workspace.get_by_text("Running revision 1")).to_be_visible()
    workspace.get_by_role("button", name="Stop graph").click()
    expect(workspace.get_by_text("Graph stopped.")).to_be_visible()
    assert ipc("studio_inspect")["document"] is None

    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as ephemeral:
        ephemeral.bind(("127.0.0.1", 0))
        input_port = ephemeral.getsockname()[1]
    osc_project = {
        "version": 2, "id": "osc-studio",
        "nodes": [node("source", "osc_in_trigger", port=input_port, path="/go",
                       listen_host="127.0.0.1", sender_host="127.0.0.1"),
                  node("delay", "delay", duration_ms=300),
                  node("number", "number", value=42),
                  node("send", "osc_out_number", host="127.0.0.1",
                       port=receiver.getsockname()[1], path="/verified")],
        "edges": [edge("d1", "source", "delay", "trigger"), edge("d2", "delay", "send", "trigger"),
                  edge("d3", "number", "send", "in")],
    }
    workspace.locator("input[type=file]").set_input_files({
        "name": "osc-studio.json", "mimeType": "application/json",
        "buffer": json.dumps(osc_project).encode(),
    })
    expect(workspace.get_by_text("Graph validated.")).to_be_visible()
    workspace.get_by_role("button", name="Run graph").click()
    expect(workspace.get_by_text("Running revision 3")).to_be_visible()
    payload = b"/go\0,\0\0\0"
    destination = ("127.0.0.1", input_port)
    sender.sendto(payload, destination)
    expect_silence(receiver, 0.4)
    assert any(
        change["port"]["node"] == "source"
        for frame in ipc("studio_inspect")["trace"] for change in frame["changes"]
    ), "Disarmed input was not received"
    ipc("show_arm", armed=True)
    expect_silence(receiver, 0.2)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as rejected:
        rejected.bind(("127.0.0.2", 0))
        rejected.sendto(payload, destination)
        expect_silence(receiver, 0.4)
    sender.sendto(payload, destination)
    receiver.settimeout(1)
    message = receiver.recv(4096)
    assert message.startswith(b"/verified\0"), message
    assert struct.unpack("!d", message[-8:])[0] == 42.0, message
    expect_silence(receiver, 0.05)
    sender.sendto(payload, destination)
    time.sleep(0.03)
    ipc("show_arm", armed=False)
    expect_silence(receiver, 0.4)
    ipc("show_arm", armed=True)
    expect_silence(receiver, 0.4)
    ipc("show_arm", armed=False)
    workspace.get_by_role("button", name="Stop graph").click()
    expect(workspace.get_by_text("Graph stopped.")).to_be_visible()
    workspace.get_by_role("button", name="Project", exact=True).click()
    with page.expect_download() as exported:
        workspace.get_by_role("button", name="Export workflow template").click()
    exported_data = json.loads(exported.value.path().read_text())
    assert exported_data["kind"] == "openkontrol_template"
    template_sink = next(node for node in exported_data["project"]["document"]["nodes"] if node["kind"] == "osc_out_number")
    assert template_sink["params"]["host"] == ""
    workspace.locator("input[type=file]").set_input_files({
        "name": "safe-template.json", "mimeType": "application/json",
        "buffer": json.dumps(exported_data).encode(),
    })
    expect(workspace.get_by_text("Opened safe-template.json")).to_be_visible()
    expect(workspace.get_by_role("button", name="Run graph")).to_be_disabled()
    assert ipc("studio_inspect")["document"] is None
    # Feed the original deck's metadata, status, and playhead packets at their
    # captured playhead cadence. Observe the cue through Graph Studio on UDP.
    def seed_track():
        for port, payload in packets:
            if port == 50000:
                sender.sendto(payload, ("127.0.0.1", 32980))
        time.sleep(0.12)
        status = [payload for port, payload in packets if port == 50002]
        for payload in status[-8:] + status[:16]:
            sender.sendto(payload, ("127.0.0.1", 50002))
        for port, payload in packets:
            if port == 50004:
                sender.sendto(payload, ("127.0.0.1", 50004))

    seed_track()
    for _ in range(24):
        tracks = ipc("cue_state")["tracks"]
        track = next((track for track in tracks if track["deck"] == 1), None)
        if track:
            break
        time.sleep(0.03)
    assert track is not None, "Cue engine did not identify deck one's captured track"
    playheads = [packet for port, packet in packets if port == 50005 and len(packet) == 13 and packet[4] == 1][:24]
    seconds = [struct.unpack("<d", packet[5:])[0] for packet in playheads]
    cue_id = "8c875fe6-6c2b-49d9-81df-c9d4862979ef"
    ipc("cue_apply", project={"version": 1, "name": "Captured cue", "cues": [{
        "id": cue_id, "track": track["id"], "name": "First cue", "deck": 1,
        "unit": "seconds", "at": (seconds[10] + seconds[11]) / 2,
    }]})
    ipc("studio_install", document={
        "version": 2, "id": "pcap-cue", "nodes": [
            node("cue", "track_cue", cue_id=cue_id),
            node("out", "osc_out_trigger", host="127.0.0.1", port=receiver.getsockname()[1], path="/captured/cue"),
        ], "edges": [edge("cue_wire", "cue", "out", "in")],
    }, modules=[])
    ipc("show_arm", armed=True)
    time.sleep(0.20)
    def play_captured_positions():
        seed_track()
        for index, payload in enumerate(playheads):
            if index:
                time.sleep(max(0.0, min(0.12, seconds[index] - seconds[index - 1])))
            sender.sendto(payload, ("127.0.0.1", 50005))
    play_captured_positions()
    receiver.settimeout(1)
    cue_packet = receiver.recv(4096)
    assert cue_packet.startswith(b"/captured/cue\0"), cue_packet
    play_captured_positions()
    expect_silence(receiver)
    ipc("show_arm", armed=False)
    play_captured_positions()
    expect_silence(receiver)
    print("PASS physical Teensy-PCAP position -> Cue engine -> Graph Studio -> real OSC, no duplicate")
    print("PASS native Studio, checkpoint, typed module, PCAP branches, timer, swap rejection, real OSC I/O and template remapping")


def workflow_acceptance(page, capture, sender, receiver):
    page.get_by_role("button", name="Graph Studio", exact=True).click()
    workspace = page.get_by_role("region", name="Graph Studio")
    receiver_port = receiver.getsockname()[1]
    quick = workspace.get_by_role("button", name="Quick Setup", exact=True)
    routes = workspace.get_by_role("button", name="Active routes", exact=True)
    run_graph = workspace.get_by_role("button", name="Run graph", exact=True)
    stop = workspace.get_by_role("button", name="Stop graph", exact=True)

    def ipc(command, **arguments):
        return page.evaluate("""([cmd, args]) => new Promise((resolve, reject) => {
          const callback = Math.floor(Math.random() * 1e9);
          const error = callback + 1e9;
          const cleanup = () => { delete window['_'+callback]; delete window['_'+error]; };
          window['_'+callback] = result => { cleanup(); resolve(result); };
          window['_'+error] = reason => { cleanup(); reject(new Error(JSON.stringify(reason))); };
          window.__TAURI_IPC__({cmd, callback, error, ...args});
        })""", [command, arguments])

    def new_graph():
        workspace.get_by_role("button", name="Project", exact=True).click()
        workspace.get_by_role("button", name="New graph", exact=True).click()
        workspace.get_by_role("button", name="Close project panel").click()

    def choose(name):
        quick.click()
        setup = workspace.get_by_role("complementary", name="Quick Setup")
        setup.get_by_role("button", name=name, exact=False).click()
        setup.get_by_label("Receiver IPv4").fill("127.0.0.1")
        setup.get_by_label("UDP port").fill(str(receiver_port))
        return setup

    announcements = [payload for port, payload in capture if port == 50000]
    statuses = [payload for port, payload in capture if port == 50002 and payload[21] == 1]
    assert len(statuses) > 5
    first = statuses[0]
    next_beat = next(payload for payload in statuses[1:] if payload[160:164] != first[160:164])

    def seed():
        for payload in announcements:
            sender.sendto(payload, ("127.0.0.1", 32980))
        time.sleep(0.16)

    def status(payload):
        sender.sendto(payload, ("127.0.0.1", 50002))
        time.sleep(0.05)

    def receive(path, argument=None):
        receiver.settimeout(1)
        packet = receiver.recv(4096)
        assert packet.split(b"\0", 1)[0] == path.encode(), packet
        if argument is not None:
            padded = (len(path) + 4) & ~3
            assert packet[padded:padded + 4] == b",i\0\0" and struct.unpack("!i", packet[-4:])[0] == argument, packet

    setup = choose("Beat → OSC")
    setup.get_by_label("OSC address").fill("/quick/beat")
    setup.get_by_role("button", name="Add & run", exact=True).click()
    expect(workspace.get_by_text("Running revision 1", exact=False)).to_be_visible(timeout=10000)
    expect(workspace.get_by_role("article", name="Deck beat", exact=True)).to_have_count(1)
    routes.click()
    panel = workspace.get_by_role("complementary", name="Active routes")
    expect(panel.get_by_text(f"127.0.0.1:{receiver_port}/quick/beat")).to_be_visible()
    seed()
    status(first)
    status(next_beat)
    expect_silence(receiver)
    ipc("show_arm", armed=True)
    expect(panel.get_by_text("Armed", exact=True)).to_be_visible()
    seed()
    status(first)
    expect_silence(receiver, 0.12)
    status(next_beat)
    receive("/quick/beat")
    status(next_beat)
    expect_silence(receiver)
    expect(run_graph).to_be_disabled()
    ipc("show_arm", armed=False)
    expect(stop).to_be_enabled()
    stop.click()
    expect(panel.get_by_text("Run a graph to install its routes.")).to_be_visible()
    new_graph()

    setup = choose("Deck → Resolume")
    setup.get_by_label("Layer", exact=True).fill("2")
    setup.get_by_label("Clip slot").fill("3")
    setup.get_by_role("button", name="Add to graph", exact=True).click()
    expect(workspace.get_by_role("article", name="Rising edge", exact=True)).to_have_count(1)
    expect(run_graph).to_be_enabled()
    run_graph.click()
    expect(workspace.get_by_text("Running revision 3", exact=False)).to_be_visible()
    ipc("show_arm", armed=True)
    time.sleep(0.2)
    seed()
    status(first)
    expect_silence(receiver, 0.15)
    # This capture has only playing states. A controlled pause fixture establishes
    # the edge; the next play and the remaining status packets are unmodified.
    paused = bytearray(first)
    paused[27] = 0
    status(paused)
    status(first)
    receive("/composition/layers/2/clips/3/connect", 1)
    status(next_beat)
    expect_silence(receiver)
    ipc("show_arm", armed=False)
    expect(stop).to_be_enabled()
    stop.click()
    expect(workspace.get_by_text("Graph stopped.", exact=True)).to_be_visible()
    new_graph()

    legacy = {"version": 1, "nodes": [{"id": 1, "kind": "deck_input", "deck": 1},
               {"id": 2, "kind": "osc_output"}], "edges": [{"from": 1, "to": 2}]}
    workspace.locator("input[type=file]").set_input_files({
        "name": "legacy-osc.json", "mimeType": "application/json",
        "buffer": json.dumps({"host": "127.0.0.1", "port": receiver_port, "graph": legacy}).encode(),
    })
    expect(workspace.get_by_role("article", name="OpenKontrol deck OSC", exact=True)).to_have_count(1)
    expect(run_graph).to_be_enabled()
    run_graph.click()
    expect(workspace.get_by_text("Running revision 5", exact=False)).to_be_visible()
    routes.click()
    expect(panel.get_by_text("Deck OSC", exact=True)).to_be_visible()
    expect(panel.get_by_text("Legacy deck OSC", exact=True)).to_have_count(0)
    ipc("show_arm", armed=True)
    expect(panel.get_by_text("Armed", exact=True)).to_be_visible()
    seed()
    status(first)
    receive_play(receiver, 1, 1)
    status(first)
    receive_play(receiver, 1, None, timeout=0.25)
    ipc("show_arm", armed=False)
    receive_play(receiver, 1, 0)
    expect(stop).to_be_enabled()
    stop.click()
    expect(panel.get_by_text("Run a graph to install its routes.")).to_be_visible()
    assert ipc("studio_routes")["routes"] == []
    print("PASS Windows Quick Setup, editable typed routes, Teensy-PCAP Beat OSC, Resolume OSC int encoding, arming, and exclusive OSC legacy ownership")

    def open_file(name, project):
        workspace.locator("input[type=file]").set_input_files({
            "name": name, "mimeType": "application/json", "buffer": json.dumps(project).encode(),
        })

    def draft_nodes():
        workspace.get_by_role("button", name="Project", exact=True).click()
        with page.expect_download() as exported:
            workspace.get_by_role("button", name="Save project", exact=True).click()
        workspace.get_by_role("button", name="Close project panel").click()
        return json.loads(exported.value.path().read_text(encoding="utf-8"))["document"]["nodes"]

    for template, device_label, terminal, settings in [
        ("BPM → MIDI Clock", "MIDI output", "MIDI Clock output", {}),
        ("Master → LTC", "Audio output", "LTC output", {"Position feed": "teensy", "Frame rate": "29.97 DF"}),
    ]:
        new_graph()
        quick.click()
        setup = workspace.get_by_role("complementary", name="Quick Setup")
        setup.get_by_role("button", name=template, exact=False).click()
        devices = setup.get_by_label(device_label)
        available = devices.locator('option:not([disabled]):not([value=""])')
        empty = setup.get_by_text("No matching output devices are available.")
        expect(available.first.or_(empty)).to_be_attached(timeout=6000)
        # Enumerate the actual inventory; the test never opens either output.
        if available.count() == 0:
            expect(empty).to_be_visible()
            print(f"SKIP {device_label} Quick Setup field test because no device is available")
            continue
        devices.select_option(available.first.get_attribute("value"))
        for label, value in settings.items():
            setup.get_by_label(label).select_option(value)
        setup.get_by_role("button", name="Add to graph", exact=True).click()
        expect(workspace.get_by_role("article", name=terminal, exact=True)).to_have_count(1)
        expect(workspace.get_by_text("Graph validated.", exact=True)).to_be_visible()
        assert ipc("studio_inspect")["document"] is None, "Draft must never activate hardware"
        print(f"PASS Windows Quick Setup and Rust validation for {template}")

    def v1(output):
        return {"version": 1, "nodes": [{"id": 1, "kind": "deck_input", "deck": 4},
                    {"id": 2, "kind": f"{output}_output"}], "edges": [{"from": 1, "to": 2}]}

    new_graph()
    open_file("legacy-midi.json", {"enabled": True, "output_port_name": "Archival MIDI", "graph": v1("midi")})
    expect(workspace.get_by_role("article", name="MIDI deck beat notes", exact=True)).to_have_count(1)
    expect(workspace.get_by_text("Graph validated.", exact=True)).to_be_visible()
    nodes = draft_nodes()
    assert len(nodes) == 1 and nodes[0]["params"] == {"deck": 4, "port": "Archival MIDI"}

    new_graph()
    open_file("legacy-ltc.json", {"enabled": True, "native_graph": v1("ltc"),
                                "device": "Archival audio", "frame_rate": "29.97 DF"})
    expect(workspace.get_by_role("article", name="LTC deck chase", exact=True)).to_have_count(1)
    expect(workspace.get_by_text("Graph validated.", exact=True)).to_be_visible()
    nodes = draft_nodes()
    assert len(nodes) == 1 and nodes[0]["params"] == {"deck": 4, "device": "Archival audio",
                                                    "frame_rate": "29.97 DF", "native": True}
    page.reload()
    expect(workspace.get_by_role("article", name="LTC deck chase", exact=True)).to_have_count(1)
    assert ipc("studio_inspect")["document"] is None
    print("PASS legacy MIDI and native LTC file migration, project export and autosave recovery")




def deployment_acceptance(page, receiver, sender, restart):
    def ipc(command, **args):
        return page.evaluate("""([cmd, args]) => new Promise((resolve, reject) => {
          const id = Math.floor(Math.random() * 1e9); const error = id + 1e9;
          const clear = () => { delete window['_'+id]; delete window['_'+error]; };
          window['_'+id] = value => { clear(); resolve(value); };
          window['_'+error] = value => { clear(); reject(new Error(JSON.stringify(value))); };
          window.__TAURI_IPC__({cmd, callback: id, error, ...args});
        })""", [command, args])

    def graph(identifier, output):
        return {"version": 2, "id": identifier, "nodes": [
            {"id": "source", "kind": "osc_in_trigger", "params": {"port": input_port, "path": "/go"}},
            {"id": "sink", "kind": "osc_out_trigger", "params": {
                "host": "127.0.0.1", "port": receiver.getsockname()[1], "path": output}},
        ], "edges": [{"id": "wire", "from": {"node": "source", "socket": "out"},
                      "to": {"node": "sink", "socket": "in"}}]}

    def started(expected, generation):
        for _ in range(100):
            state = ipc("studio_inspect")
            if not state["restoring"]:
                assert state["restore_error"] is None, state
                assert state["generation"] == generation, state
                assert (state["document"] or {}).get("id") == expected, state
                show = ipc("show_status")
                assert not show["armed"] and not show["restore_blocked"], show
                return
            time.sleep(0.05)
        raise AssertionError("Graph startup did not finish")

    def send():
        sender.sendto(b"/go\0,\0\0\0", ("127.0.0.1", input_port))

    def receives_one(path):
        receiver.settimeout(1)
        assert receiver.recv(4096).split(b"\0", 1)[0] == path
        expect_silence(receiver, 0.1)

    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.bind(("127.0.0.1", 0))
        input_port = probe.getsockname()[1]

    # config.json contained a v1 receiver. It is converted to the first graph.
    started("imported-startup-routes", 1)
    deployed = ipc("studio_inspect")["document"]
    assert len(deployed["nodes"]) == 1 and deployed["nodes"][0]["params"]["deck"] == 1
    page.evaluate("location.hash = 'routing'")
    expect(page.get_by_role("region", name="Graph Studio")).to_be_visible()
    expect(page.get_by_role("complementary", name="Active routes")).to_be_visible()
    assert ipc("studio_install", document=graph("first", "/first"), modules=[], expectedGeneration=1) == 2
    assert ipc("studio_install", document=graph("second", "/second"), modules=[], expectedGeneration=2) == 3
    workspace = page.get_by_role("region", name="Graph Studio")
    workspace.locator("input[type=file]").set_input_files({
        "name": "draft.json", "mimeType": "application/json",
        "buffer": json.dumps(graph("unsaved-show-draft", "/draft")).encode(),
    })
    expect(workspace.get_by_text("Draft differs", exact=False)).to_be_visible()
    page.get_by_role("button", name="Live", exact=True).click()
    ipc("show_arm", armed=True)
    time.sleep(0.2)
    send()
    receives_one(b"/second")
    # End the entire process while armed and retry against the same profile.
    page = restart()
    started("second", 3)
    send()
    expect_silence(receiver)
    page.evaluate("location.hash = 'studio/routes'")
    expect(page.get_by_role("complementary", name="Active routes").get_by_text("Separate from your draft", exact=False)).to_be_visible()
    assert ipc("studio_rollback", generation=3) == 4
    started("first", 4)
    ipc("show_arm", armed=True)
    time.sleep(0.2)
    send()
    receives_one(b"/first")
    ipc("show_arm", armed=False)
    ipc("studio_stop", generation=4)
    page = restart()
    started(None, 5)
    send()
    expect_silence(receiver)
    assert ipc("studio_routes")["routes"] == []
    print("PASS startup migration, draft isolation, runner without editor, restart disarmed, rollback and persistent stop")


def native_cue_acceptance(page, sender, receiver, restart):
    """Documented wire fixtures on localhost, for software acceptance only."""
    stopped = Event()
    mounted = Event()
    mounted.set()
    discovery = bytearray(0x36)
    discovery[:10] = b"Qspt1WmJOL"
    discovery[10] = 6
    discovery[12:20] = b"CDJ-3000"
    discovery[0x24] = 1
    discovery[0x26:0x2C] = b"\x02\x00\x00\x00\x00\x01"
    status = bytearray(0x200)
    status[:11] = b"Qspt1WmJOL\x0a"
    status[0x20:0x22] = bytes([3, 1])
    struct.pack_into(">H", status, 0x22, len(status) - 0x24)
    status[0x24] = 1
    status[0x28:0x2B] = bytes([1, 3, 1])
    struct.pack_into(">I", status, 0x2C, 217)
    status[0x73] = 4
    status[0x7B] = 3
    status[0x89] = 0x60
    status[0x8D] = 0x10
    struct.pack_into(">H", status, 0x92, 12_000)
    position = bytearray(0x3C)
    position[:11] = b"Qspt1WmJOL\x0b"
    position[0x21] = 1
    struct.pack_into(">I", position, 0x24, 239)
    start = [time.monotonic()]

    def stream():
        published = 0.0
        while not stopped.is_set():
            now = time.monotonic()
            if now - published >= 0.16:
                status[0x6F] = 0 if mounted.is_set() else 4
                sender.sendto(discovery, ("127.0.0.1", 32980))
                sender.sendto(status, ("127.0.0.1", 50002))
                published = now
            struct.pack_into(">I", position, 0x28, max(0, round((now - start[0]) * 1000)))
            sender.sendto(position, ("127.0.0.1", 50001))
            stopped.wait(0.030)

    def ipc(command, **args):
        return page.evaluate("""([cmd, args]) => new Promise((resolve, reject) => {
          const id = Math.floor(Math.random() * 1e9); const error = id + 1e9;
          const clear = () => { delete window['_'+id]; delete window['_'+error]; };
          window['_'+id] = value => { clear(); resolve(value); };
          window['_'+error] = value => { clear(); reject(new Error(JSON.stringify(value))); };
          window.__TAURI_IPC__({cmd, callback: id, error, ...args});
        })""", [command, args])

    def wait_for(predicate, message):
        for _ in range(75):
            result = predicate(ipc("cue_state"))
            if result:
                return result
            time.sleep(0.05)
        raise AssertionError(message)

    feed = Thread(target=stream, daemon=True)
    feed.start()
    try:
        mount = wait_for(lambda state: next(iter(state["mounts"]), None), "USB mount unavailable")
        page.get_by_role("button", name="Cue timeline", exact=True).click()
        timeline = page.get_by_role("region", name="Cue timeline")
        profiles = timeline.locator("details").filter(has_text="CDJ media profiles")
        if not profiles.evaluate("(panel) => panel.open"):
            profiles.locator("summary").click()
        timeline.get_by_label("Media profile name").fill("Tour USB")
        timeline.get_by_role("button", name="Add profile", exact=True).click()
        assert ipc("cue_state")["tracks"] == []
        timeline.get_by_label("Mounted media slot").select_option(mount["mount"])
        timeline.get_by_role("button", name="Confirm mounted media", exact=True).click()
        track = wait_for(lambda state: next(iter(state["tracks"]), None), "Confirmed track unavailable")
        assert track["native"] is True and track["duration"] == 239 and track["title"] == "Tour USB · #217"
        timeline.get_by_label("Preview position").fill("2")
        timeline.get_by_role("button", name="Add cue at cursor", exact=True).click()
        timeline.get_by_role("button", name="Install cue project", exact=True).click()
        project = wait_for(lambda state: state["project"], "Cue project was not installed")
        assert project["cues"][0]["track"] == track["id"]
        assert project["cues"][0]["at"] == 2
        profile = project["media"][0]
        cue = project["cues"][0]["id"]
        ipc("studio_install", document={
            "version": 2, "id": "native-cue",
            "nodes": [
                {"id": "cue", "kind": "track_cue", "params": {"cue_id": cue}},
                {"id": "receiver", "kind": "osc_out_trigger", "params": {
                    "host": "127.0.0.1", "port": receiver.getsockname()[1], "path": "/native/cue",
                }},
            ],
            "edges": [{"id": "route", "from": {"node": "cue", "socket": "out"}, "to": {"node": "receiver", "socket": "in"}}],
        }, modules=[], expectedGeneration=0)

        page.get_by_role("button", name="Preflight", exact=True).click()
        readiness = page.get_by_role("region", name="Cue readiness")
        expect(readiness.get_by_text("Track and playhead available")).to_be_visible()
        expect(page.get_by_label("Graph Studio outputs").get_by_text("/native/cue", exact=False)).to_be_visible()

        start[0] = time.monotonic()
        expect_silence(receiver, timeout=2.4)
        start[0] = time.monotonic()
        assert ipc("show_arm", armed=True)["armed"] is True
        try:
            ipc("cue_bind_media", player=1, slot="usb", mount=mount["mount"], profile=None)
        except Exception as error:
            assert "disarm" in str(error).lower(), str(error)
        else:
            raise AssertionError("Media binding changed during a live show")
        receiver.settimeout(4)
        assert receiver.recv(4096).startswith(b"/native/cue\0")
        start[0] = time.monotonic()
        expect_silence(receiver, timeout=2.5)

        mounted.clear()
        wait_for(lambda state: not state["mounts"], "USB unmount not observed")
        mounted.set()
        remount = wait_for(lambda state: next(iter(state["mounts"]), None), "USB remount not observed")
        assert remount["mount"] != mount["mount"] and remount["profile"] is None
        assert ipc("cue_state")["tracks"] == []
        page.get_by_role("button", name="Preflight", exact=True).click()
        expect(readiness.get_by_text("Confirm the source media", exact=False)).to_be_visible()
        page = restart()
        assert ipc("cue_state")["project"]["media"] == [profile]
        fresh = wait_for(lambda state: next(iter(state["mounts"]), None), "USB missing after restart")
        assert fresh["profile"] is None
        ipc("cue_bind_media", player=1, slot="usb", mount=fresh["mount"], profile=profile)
        recovered = wait_for(lambda state: next(iter(state["tracks"]), None), "Track missing after confirmation")
        assert recovered["id"] == track["id"]
        page.get_by_role("button", name="Show", exact=True).click()
        page.get_by_role("button", name="Start recording", exact=True).click()
        expect(page.get_by_text("events recorded", exact=False)).to_be_visible()
        start[0] = time.monotonic()
        expect_silence(receiver, timeout=2.6)
        page.get_by_role("button", name="Stop and save", exact=True).click()
        expect(page.get_by_text("Recording saved.", exact=True)).to_be_visible()
        filename = page.get_by_label("Saved recording", exact=True).input_value()
        assert ipc("cue_rehearsal_media", filename=filename)[0]["mount"] == fresh["mount"]
        skipped = ipc("cue_rehearse", project=project, filename=filename)
        assert skipped["unconfirmed_native_media"] and not skipped["hits"]
        report = ipc("cue_rehearse", project=project, filename=filename, media={fresh["mount"]: profile["id"]})
        assert not report["unconfirmed_native_media"]
        assert [hit["cue_id"] for hit in report["hits"]] == [cue]
        assert [(out["node"], out["count"]) for out in report["planned_outputs"]] == [("receiver", 1)]
        expect_silence(receiver)
        print("Native cue software fixture: media, preflight, single OSC, cold start, capture and silent rehearsal passed")
    finally:
        stopped.set()
        feed.join(timeout=2)


def rekordbox_acceptance(page, filename, sender, receiver, restart):
    """Uses the public Device Library for real analysis, with a localhost wire fixture."""
    def ipc(command, **args):
        return page.evaluate("""([cmd, args]) => new Promise((resolve, reject) => {
          const id = Math.floor(Math.random() * 1e9); const error = id + 1e9;
          const clear = () => { delete window['_'+id]; delete window['_'+error]; };
          window['_'+id] = value => { clear(); resolve(value); };
          window['_'+error] = value => { clear(); reject(new Error(JSON.stringify(value))); };
          window.__TAURI_IPC__({cmd, callback: id, error, ...args});
        })""", [command, args])

    page.get_by_role("button", name="Cue timeline", exact=True).click()
    view = page.get_by_role("region", name="Cue timeline")
    profile = {"id": str(uuid4()), "name": "Tour Device Library"}
    export = ipc("cue_open_export", filename=str(filename.resolve()))
    assert export["tracks"] == 2
    records = ipc("cue_search_export", token=export["token"], query="Demo Track 1")
    assert [record["record"] for record in records] == [1]
    analysis = ipc("cue_import_analysis", token=export["token"], record=1, library=profile["id"])
    view.locator("input[type=file]").set_input_files({
        "name": "analyzed-project.json", "mimeType": "application/json",
        "buffer": json.dumps({"version": 1, "name": "Export show", "media": [profile],
                              "cues": [], "analyses": [analysis]}).encode(),
    })
    canvas = view.get_by_label("Imported waveform", exact=True)
    expect(canvas).to_be_visible()
    assert canvas.evaluate("""canvas => {
      const pixels = canvas.getContext('2d').getImageData(0,0,canvas.width,canvas.height).data;
      return pixels.some((channel,index) => index % 4 === 3 && channel !== 0);
    }"""), "Imported waveform did not draw pixels"
    view.get_by_role("button", name="Add cue at cursor", exact=True).click()
    view.get_by_label("Cue unit").select_option("beat")
    view.get_by_label("Cue position").fill("9")
    view.get_by_role("button", name="Install cue project", exact=True).click()
    expect(view.get_by_text("Cue project loaded.", exact=True)).to_be_visible()
    project = ipc("cue_installed_project")
    analysis = project["analyses"][0]
    profile = project["media"][0]
    cue = project["cues"][0]
    assert cue["track"] == analysis["track"] and cue["unit"] == "beat" and cue["at"] == 9
    assert analysis["waveform"]["kind"] == "three_band"
    assert len(analysis["waveform"]["points"]) == 1200
    grid = analysis["grid"]
    project["cues"].append(dict(cue, id=str(uuid4()), unit="seconds",
                                at=(grid[7][0] + grid[8][0]) / 2000))
    ipc("cue_apply", project=project)
    page = restart()
    assert ipc("cue_track_analysis", track=analysis["track"]) == analysis

    def node(identifier, kind, **params):
        return {"id": identifier, "kind": kind, "params": params}

    nodes, edges = [], []
    for kind, selected in zip(("beat", "seconds"), project["cues"]):
        nodes.append(node(kind, "track_cue", cue_id=selected["id"]))
        nodes.append(node(f"{kind}_out", "osc_out_trigger", host="127.0.0.1",
                          port=receiver.getsockname()[1], path=f"/grid/{kind}"))
        edges.append({"id": kind, "from": {"node": kind, "socket": "out"},
                      "to": {"node": f"{kind}_out", "socket": "in"}})
    ipc("studio_install", document={"version": 2, "id": "export-grid", "nodes": nodes, "edges": edges},
        modules=[], expectedGeneration=0)

    announce = bytearray(0x36)
    announce[:11] = b"Qspt1WmJOL\x06"
    announce[12:24] = b"CDJ-2000NXS2"
    announce[0x24] = 1
    announce[0x26:0x2c] = b"\x02\x00\x00\x00\x00\x02"
    status = bytearray(0x124)
    status[:11] = b"Qspt1WmJOL\x0a"
    status[0x20:0x22] = bytes([3, 1])
    struct.pack_into(">H", status, 0x22, len(status) - 0x24)
    status[0x24] = 1
    status[0x28:0x2b] = bytes([1, 3, 1])
    struct.pack_into(">I", status, 0x2c, analysis["record"])
    status[0x73], status[0x7b], status[0x89], status[0x8d] = 4, 3, 0x60, 0x10
    pulse = bytearray(0x60)
    pulse[:11] = b"Qspt1WmJOL\x28"
    pulse[0x21], pulse[0x55] = 1, 0x10
    initial = 4
    times = [entry[0] for entry in grid]
    start = [None]
    stopped = Event()

    def stream():
        published = 0.0
        last = initial
        while not stopped.is_set():
            now = time.monotonic()
            clock = start[0]
            beat = initial if clock is None else bisect_right(times, times[initial - 1] + (now - clock) * 1000)
            beat = max(initial, min(beat, 14))
            phase = grid[beat - 1][1]
            bpm = round(6_000_000 / (times[beat - 1] - times[beat - 2]))
            if beat != last:
                pulse[0x5c] = phase
                struct.pack_into(">H", pulse, 0x5a, bpm)
                sender.sendto(pulse, ("127.0.0.1", 50001))
            if beat != last or now - published >= 0.105:
                struct.pack_into(">I", status, 0xa0, beat)
                struct.pack_into(">H", status, 0x92, bpm)
                status[0xa6] = phase
                sender.sendto(announce, ("127.0.0.1", 32980))
                sender.sendto(status, ("127.0.0.1", 50002))
                published = now
            last = beat
            stopped.wait(0.012)

    feed = Thread(target=stream, daemon=True)
    feed.start()
    try:
        for _ in range(75):
            mounts = ipc("cue_state")["mounts"]
            if mounts:
                break
            time.sleep(0.05)
        else:
            raise AssertionError("The older-CDJ fixture's mount was not observed")
        ipc("cue_bind_media", player=1, slot="usb", mount=mounts[0]["mount"], profile=profile)
        assert ipc("show_arm", armed=True)["armed"]
        time.sleep(0.6)
        start[0] = time.monotonic()
        receiver.settimeout(6)
        assert receiver.recv(4096).startswith(b"/grid/beat\0"), "Only the beat cue is eligible on a beat-grid position"
        checks = {item["id"]: item for item in ipc("studio_routes")["cue_checks"]}
        assert checks[cue["id"]]["ready"]
        assert not checks[project["cues"][1]["id"]]["ready"]
        assert ipc("cue_state")["tracks"][0]["grid_position"]
        page.get_by_role("button", name="Live", exact=True).click()
        deck = page.get_by_role("article", name="Deck 1", exact=True)
        expect(deck.get_by_text("Demo Track 1", exact=True)).to_be_visible()
        expect(deck.get_by_label("Imported waveform", exact=True)).to_be_visible()
        start[0] = time.monotonic()
        expect_silence(receiver, timeout=3.0)
        print("PASS real rekordbox export, waveform canvas, restart and isolated older-deck beat-only route")
    finally:
        stopped.set()
        feed.join(timeout=2)


def run(args):
    if b"com.openkontrol.routingacceptance" not in args.exe.read_bytes():
        raise RuntimeError("Use a debug desktop built with the isolated routingacceptance bundle identifier")
    profile = Path(os.environ["APPDATA"]) / "com.openkontrol.routingacceptance" / "config.json"
    if profile.exists():
        raise RuntimeError(f"An existing isolated test profile would override the fixture: {profile}")
    root = Path(__file__).resolve().parents[1]
    config = json.loads((root / "config.json").read_text(encoding="utf-8-sig"))
    config["require_show_arm"] = True
    config["network"].update(bind_address="127.0.0.1", discovery_port=32980)
    config["api"].update(bind_address="127.0.0.1", rest_port=32981, websocket_port=32982)
    config["osc"].update(enabled=True, port=0, destinations=[])
    for service in ("midi", "smpte", "plugin"):
        config[service]["enabled"] = args.workflow_only and service in ("midi", "smpte")
    if args.workflow_only:
        config["midi"].update(output_port_name=None, source_deck=None, graph=None)
        config["smpte"].update(auto_start=False, simulator_graph=None, native_graph=None)
    capture = list(captured_packets(args.capture))
    packets = [payload for port, payload in capture if port == 50002]
    assert len(packets) > 10, "Missing captured deck status"
    with tempfile.TemporaryDirectory(prefix="openkontrol-routing-", ignore_cleanup_errors=True) as directory, socket.socket(
        socket.AF_INET, socket.SOCK_DGRAM
    ) as receiver, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sender:
        scratch = Path(directory)
        config["storage"].update(db_path=str(scratch / "tracks.db"), recording_dir=str(scratch / "recordings"))
        receiver.bind(("127.0.0.1", 0))
        if not (args.workflow_only or args.studio_only or args.native_cues_only or args.rekordbox_export):
            config["osc"]["destinations"] = [{"host": "127.0.0.1", "port": receiver.getsockname()[1], "source_deck": 1}]
        (scratch / "config.json").write_text(json.dumps(config), encoding="utf-8")
        sender.bind(("127.0.0.1", 0))
        environment = dict(os.environ, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=32983",
                           WEBVIEW2_USER_DATA_FOLDER=str(scratch / "webview"),
                           OPENKONTROL_TEST_DEPLOYMENT_DIR=str(scratch / "deployment"))
        with (scratch / "desktop.log").open("w+", encoding="utf-8") as log:
            process = subprocess.Popen([str(args.exe.resolve())], cwd=scratch, env=environment, stdout=log, stderr=log)
            try:
                with sync_playwright() as playwright:
                    def attach():
                        for _ in range(80):
                            try:
                                urlopen("http://127.0.0.1:32983/json/version", timeout=0.15).close()
                                break
                            except OSError:
                                if process.poll() is not None:
                                    raise RuntimeError("The isolated desktop process exited")
                                time.sleep(0.2)
                        browser = playwright.chromium.connect_over_cdp("http://127.0.0.1:32983")
                        page = browser.contexts[0].pages[0]
                        page.locator("#root").wait_for(state="attached")
                        page.on("dialog", lambda dialog: dialog.accept())
                        return page

                    def restart():
                        nonlocal process
                        process.terminate()
                        process.wait(timeout=10)
                        for _ in range(30):
                            try:
                                urlopen("http://127.0.0.1:32983/json/version", timeout=0.1).close()
                            except OSError:
                                break
                            time.sleep(0.1)
                        process = subprocess.Popen([str(args.exe.resolve())], cwd=scratch, env=environment, stdout=log, stderr=log)
                        return attach()

                    page = attach()
                    page.evaluate(r"""Object.keys(localStorage)
                        .filter(key => /^openkontrol\.(?:(route|studio)-draft\.|studio-node-presets$)/.test(key))
                        .forEach(key => localStorage.removeItem(key))""")
                    with urlopen("http://127.0.0.1:32981/status", timeout=3) as response:
                        assert json.load(response)["show"]["armed"] is False
                    if args.workflow_only:
                        workflow_acceptance(page, capture, sender, receiver)
                        return
                    if args.studio_only:
                        studio_acceptance(page, capture, sender, receiver)
                        return
                    if args.native_cues_only:
                        native_cue_acceptance(page, sender, receiver, restart)
                        return
                    if args.rekordbox_export:
                        rekordbox_acceptance(page, args.rekordbox_export, sender, receiver, restart)
                        return
                    deployment_acceptance(page, receiver, sender, restart)
            except Exception:
                log.seek(0)
                print(log.read())
                raise
            finally:
                process.terminate()
                process.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--capture", type=Path, required=True)
    parser.add_argument("--studio-only", action="store_true")
    parser.add_argument("--workflow-only", action="store_true")
    parser.add_argument("--native-cues-only", action="store_true")
    parser.add_argument("--rekordbox-export", type=Path)
    run(parser.parse_args())
