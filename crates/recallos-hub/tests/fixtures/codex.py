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
    model = None
    for line in sys.stdin:
        request = json.loads(line)
        if "id" not in request:
            continue
        method = request["method"]
        params = request["params"]
        if method == "thread/start":
            model = params["model"]
        result = {
            "initialize": {},
            "thread/start": {"thread": {"id": "thread"}},
            "turn/start": {"turn": {"id": "turn"}},
        }[method]
        emit({"id": request["id"], "result": result})
        if method != "turn/start":
            continue
        if probe_config:
            base = re.search(r'base_url="([^"]+)"', probe_config)[1]
            payload = {
                "model": model, "tools": [],
                "text": {"format": {
                    "type": "json_schema", "strict": True, "schema": params["outputSchema"],
                }},
            }
            if "serviceTierForTurn" in params:
                payload["service_tier"] = params["serviceTierForTurn"]
            with urllib.request.urlopen(urllib.request.Request(
                base + "/responses", json.dumps(payload).encode(),
                {"Content-Type": "application/json"},
            ), timeout=5):
                pass
            continue

        context = json.loads(params["input"][0]["text"])
        if context["message"] == "Verify Fast options":
            assert model == "fixture-fast"
            assert params["serviceTierForTurn"] == "priority"
        if context["message"] == "Draft a title" and model == "fixture-fast":
            assert params["effort"] == "high"
        if context["message"] in ("Propose updates", "Verify Fast options", "Draft for this file"):
            assert context["document"] == {"name": "notes.md", "text": "Selected contents"}
        if context["message"] in ("Propose updates", "Verify Fast options"):
            assert context["allowed_domains"] == ["school"]
            assert [node["title"] for node in context["nodes"]] == ["School note"]
            assert len(context["sources"]) == 1
            assert context["sources"][0]["text"] == "School evidence"
            assert not context["edges"]
        proposal = {
            "message": "Before and after.",
            "operations": [] if not context["nodes"] else [{
                "op": "update_node", "id": context["nodes"][0]["id"],
                "title": "Proposed title", "kind": None, "summary": None,
                "properties": None, "confidence": None,
            }],
            "replacement_text": "Replacement contents" if "document" in context else None,
        }
        if context["message"].startswith("Standalone"):
            assert not any(context[key] for key in ("allowed_domains", "nodes", "edges", "sources"))
            assert "workspace" not in context
            assert model == "fixture"
            assert params["serviceTierForTurn"] == "default"
        if context.get("workspace", {}).get("cached_graph"):
            assert context["workspace"]["can_edit_graph"] is False
            assert not context["sources"]
            if "my projects" in context["message"]:
                expected = ["Synthetic project"]
            elif context["message"] in ("Find Velocity Calibrations", "Tell me more", "More"):
                expected = ["Velocity Calibrations"]
            else:
                expected = ["Synthetic personal digest"]
            assert [node["title"] for node in context["nodes"]] == expected
            proposal["message"] = expected[0]
            proposal["operations"] = []
        if context["message"] == "Standalone follow-up":
            prior, = context["history"]
            assert prior["message"] == "Standalone introduction"
            assert prior["answer"] == "Before and after."
            assert "pending_operations" not in prior
        if context["message"] == "Standalone private follow-up omitted":
            assert "history" not in context
        if context["message"] == "Automatically apply the title":
            proposal["message"] = "**Proposed title**\n\n- Applied by RecallOS when auto-apply is enabled."
        if context["message"] == "Make that shorter":
            prior, = context["history"]
            assert prior["message"] == "Draft a title"
            assert prior["answer"] == "Before and after."
            pending, = prior["pending_operations"]
            assert pending["id"] == context["nodes"][0]["id"]
            assert pending["title"] == "Proposed title"
            assert "pending_replacement" not in prior
            proposal["message"] = "Shortened the draft."
            proposal["operations"][0]["title"] = "Short"
        if context["message"] == "Shorten the file draft":
            prior, = context["history"]
            assert prior["pending_replacement"] == "Replacement contents"
            assert context["document"]["text"] == "Selected contents"
            proposal["replacement_text"] = "Short file draft"
        if context["message"] == "Check scope isolation":
            assert "history" not in context
        if context["message"] == "Refer to earlier context":
            prior, = context["history"]
            assert prior["message"] == "Draft a title"
            assert "pending_operations" not in prior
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
    emit({"models": [
        {"slug": "fixture", "display_name": "Fixture", "priority": 1,
         "visibility": "list", "supported_in_api": True},
        {"slug": "fixture-fast", "display_name": "Fixture Fast", "priority": 2,
         "visibility": "list", "supported_in_api": True,
         "supported_reasoning_levels": [{"effort": "low"}, {"effort": "high"}],
         "service_tiers": [{"id": "priority", "name": "Fast"}]},
    ]})
elif sys.argv[1] == "app-server":
    app_server()
