#!/usr/bin/env python3
"""A local Codex app-server double for the hub's protocol test."""
import json
import re
import sys
import urllib.request


def emit(value):
    print(json.dumps(value), flush=True)


def notification(method, **params):
    emit({
        "method": method,
        "params": {"threadId": "thread", "turnId": "turn", **params},
    })


def app_server():
    probe_config = next((arg for arg in sys.argv if "base_url=" in arg), None)
    for line in sys.stdin:
        request = json.loads(line)
        if "id" not in request:
            continue
        method = request["method"]
        result = {
            "initialize": {},
            "thread/start": {"thread": {"id": "thread"}},
            "turn/start": {"turn": {"id": "turn"}},
        }[method]
        emit({"id": request["id"], "result": result})
        if method != "turn/start":
            continue
        params = request["params"]
        if probe_config:
            base = re.search(r'base_url="([^"]+)"', probe_config)[1]
            payload = {
                "model": "fixture", "tools": [],
                "text": {"format": {
                    "type": "json_schema", "strict": True, "schema": params["outputSchema"],
                }},
            }
            with urllib.request.urlopen(urllib.request.Request(
                base + "/responses", json.dumps(payload).encode(),
                {"Content-Type": "application/json"},
            ), timeout=5):
                pass
            continue

        context = json.loads(params["input"][0]["text"])
        assert context["allowed_domains"] == ["school"]
        assert context["document"] == {"name": "notes.md", "text": "Selected contents"}
        assert [node["title"] for node in context["nodes"]] == ["School note"]
        assert len(context["sources"]) == 1
        assert context["sources"][0]["text"] == "School evidence"
        assert not context["edges"]
        proposal = {
            "message": "Before and after.",
            "operations": [{
                "op": "update_node", "id": context["nodes"][0]["id"],
                "title": "Proposed title", "kind": None, "summary": None,
                "properties": None, "confidence": None,
            }],
            "replacement_text": "Replacement contents",
        }
        answer = json.dumps(proposal)
        notification("item/reasoning/textDelta", delta="Private reasoning")
        notification("item/reasoning/summaryTextDelta", delta="Reviewing one note")
        notification("item/agentMessage/delta", itemId="msg", delta=answer[:24])
        notification("item/agentMessage/delta", itemId="msg", delta=answer[24:])
        notification("item/completed", item={"type": "agentMessage", "text": answer})
        notification("turn/completed", turn={"id": "turn", "status": "completed"})


if sys.argv[1:3] == ["features", "list"]:
    print("shell_tool true\nplugins true\nview_image true")
elif sys.argv[1:4] == ["debug", "models", "--bundled"]:
    emit({"models": [{"slug": "fixture", "visibility": "list", "supported_in_api": True}]})
elif sys.argv[1] == "app-server":
    app_server()
