"""One real host, two independently requested tools and a checked XLSX."""
import http.server
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import threading
import xml.etree.ElementTree as xml
import zipfile

from acceptance import LOOPBACK, HISTORY, result, terminal
from demo import prepare

WORKBOOK = "excel_create_workbook"


def request(index):
    def select(message):
        candidate, = result(message, index)["candidates"]
        return {"id": candidate["id"]}
    return select


def values(message):
    return {"values": [int(item["text"]) for item in result(message, 5)["messages"]]}


def exercise(binary, root, provider):
    provider.calls, provider.paths = [], []
    provider.reads = {0: "find_connector", 1: "find_connector",
                      2: "request_connector", 3: "request_connector", 5: HISTORY, 6: WORKBOOK}
    provider.arguments = {0: {"need": "Slack"}, 1: {"need": "Excel"},
                          2: request(0), 3: request(1), 5: {"channel": "#launch"}, 6: values}
    provider.replies = {4: "Please review both requests.", 7: "The workbook is ready."}
    folder = root / "demo"
    pins = prepare(folder)
    config = root / "local.toml"
    config.write_text(LOOPBACK["CONFIG"].format(port=provider.server_port))
    node = shutil.which(os.getenv("CONNECT_FIXTURE_NODE", "node"))
    env = dict(HOME=str(root), PATH=os.defpath, TMPDIR=str(root), XDG_CONFIG_HOME=str(root / "config"),
               XDG_STATE_HOME=str(root / "state"), OPENAI_API_KEY="fixture-only")
    args = [binary, "agent", "--config", config, "--model", "gpt-6.1-sol", "--node", Path(node).resolve(),
            "--mirror", folder / "mirror", "--continue-after-approval"]
    for service, pin in pins.items():
        args.extend(["--recipe", folder / f"{service}.json", pin])
    output = folder / "output/launch.xlsx"
    with terminal(args, root, env) as send:
        pending = send("Put the numbers from Slack #launch into Excel and total them.")
        assert "Please review both requests." in pending, pending
        assert "/review 1" in pending and "/review 2" in pending, pending
        assert "Type a task" in send("/review invalid")
        assert "Type a task" in send("/review 0")
        for index, service in enumerate(pins, 1):
            assert not output.exists()
            send("/review", f"Type approve {service} or deny {service} > ".encode())
            send(f"approve {service}", f"Type install {service} > ".encode())
            send(f"install {service}", f"Type launch {service} > ".encode())
            ready = send(f"launch {service}")
            assert "available to this agent" in ready, ready
            if index == 1:
                assert not output.exists() and len(provider.calls) == 5
        assert "The workbook is ready." in ready, ready
        assert "No unique matching open request" in send("/review")
        assert len(provider.calls) == 8
    assert result(provider.calls[7], 6) == {"file": "launch.xlsx", "sum": 54}
    for i, message in enumerate(provider.calls):
        names = {tool["name"] for tool in message["tools"]}
        assert (HISTORY in names) == (i >= 5) and (WORKBOOK in names) == (i >= 5)
        assert str(folder) not in json.dumps(message)
    with zipfile.ZipFile(output) as archive:
        assert archive.testzip() is None
        sheet = xml.fromstring(archive.read("xl/worksheets/sheet1.xml"))
        assert [node.text for node in sheet.findall(".//{*}v")] == ["12", "18", "24", "54"]
    assert not list(root.glob("connect-agent-*"))
    print("One agent requested both connectors, read the channel, wrote launch.xlsx and exited.")
    print("Verified workbook cells 12, 18, 24 and 54.")


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        raise SystemExit("Usage: python3 -B workbook_acceptance.py PATH_TO_MEERKAT_CONNECT")
    with tempfile.TemporaryDirectory() as tmp, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), LOOPBACK["Provider"]) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), server)
        finally:
            server.shutdown()
            worker.join()
