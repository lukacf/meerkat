"""Counting local MCP modules shared by the two SDK gateway suites."""

import json
import sys
from pathlib import Path

module, log = sys.argv[1:]
name = {"router": "routing.resolve", "delivery": "delivery.send"}[module]
tool = {"name": name, "description": "Count calls locally", "inputSchema": {"type": "object"}}

for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    params = request.get("params", {})
    if method == "initialize":
        result = {
            "protocolVersion": params["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": module, "version": "1.0"},
        }
    elif method == "tools/list":
        result = {"tools": [tool]}
    elif method == "tools/call" and params["name"] == name:
        if module == "router":
            answer = {"sink": "test", "target_module": "delivery"}
        else:
            with Path(log).open("a") as output:
                print("dispatch", file=output)
            answer = params["arguments"]["payload"].get("fixture")
        result = {"content": [{"type": "text", "text": json.dumps(answer)}]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
