"""Exercise the installed hub binary over HTTP using a disposable database."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def check_mcp(binary, origin, token, school_id):
    env = {**os.environ, "RECALLOS_HUB_URL": origin, "RECALLOS_MCP_TOKEN": token}
    def request(seq, method, params):
        return {"jsonrpc": "2.0", "id": seq, "method": method, "params": params}

    messages = [
        request(1, "initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                                  "clientInfo": {"name": "release-smoke", "version": "1"}}),
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        request(2, "tools/list", {}),
        request(3, "tools/call", {"name": "recall_search", "arguments": {"query": "notebook"}}),
        request(4, "tools/call", {"name": "recall_write_fact", "arguments": {
            "title": "Unauthorized note", "domain": "school", "kind": "note", "summary": "fixture"
        }}),
    ]
    output = subprocess.run([binary, "stdio"], env=env, check=True, text=True,
                            input="".join(json.dumps(m) + "\n" for m in messages),
                            capture_output=True, timeout=15).stdout
    replies = {r["id"]: r for r in map(json.loads, output.splitlines())}
    assert replies[1]["result"]["protocolVersion"] == "2025-11-25"
    names = {t["name"] for t in replies[2]["result"]["tools"]}
    assert names == {"recall_search", "recall_entity", "recall_profile", "recall_timeline",
                     "recall_write_fact"}
    search = json.dumps(replies[3]["result"])
    assert school_id in search and "personal notebook" not in search
    assert replies[4].get("error") or replies[4]["result"].get("isError")


def check_worker(binary, directory, origin, token, call):
    root = Path(directory) / "documents"
    root.mkdir()
    (root / "journal.md").write_text("Synthetic integration fixture", encoding="utf-8")
    token_file = Path(directory) / "worker-token"
    token_file.touch(mode=0o600)
    token_file.write_text(token)
    config = Path(directory) / "worker.json"
    config.write_text(json.dumps({
        "hub": origin, "hub_token_file": str(token_file), "domain": "projects",
        "device": "fixture", "state_dir": str(Path(directory) / "worker-state"),
        "source": {"type": "local_fs", "root": str(root), "root_id": "sample-docs"},
    }))
    for _ in range(2):
        subprocess.run([binary, "run", str(config), "--once"], check=True, timeout=20)
    graph = call("GET", "/v1/graph?domains=projects")
    assert len(graph["nodes"]) == 1, graph
    node = call("GET", "/v1/nodes/" + graph["nodes"][0]["id"])
    assert "Synthetic integration fixture" in node["sources"][0]["raw_text"]


def run(binary, directory):
    db = Path(directory) / "graph.sqlite"
    command = [binary, "--database", str(db)]
    admin = json.loads(subprocess.check_output(
        command + ["client", "create", "--name", "fixture-admin", "--admin"]
    ))["token"]
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    origin = f"http://127.0.0.1:{port}"

    def call(method, path, body=None, token=admin, expected=200):
        payload = None if body is None else json.dumps(body).encode()
        request = Request(origin + path, data=payload, method=method, headers={
            "Authorization": f"Bearer {token}", "Content-Type": "application/json",
        })
        try:
            response = urlopen(request, timeout=5)
        except HTTPError as exc:
            response = exc
        with response:
            raw = response.read()
            assert response.status == expected, (method, path, response.status, raw)
            return json.loads(raw) if raw else None

    def start():
        proc = subprocess.Popen(command + ["serve", "--bind", f"127.0.0.1:{port}"])
        try:
            for _ in range(80):
                if proc.poll() is not None:
                    raise RuntimeError(f"hub exited with {proc.returncode}")
                try:
                    call("GET", "/health")
                    return proc
                except OSError:
                    time.sleep(0.05)
            raise RuntimeError("hub failed to become healthy")
        except BaseException:
            proc.terminate()
            proc.wait(timeout=5)
            raise

    def stop(proc):
        proc.terminate()
        proc.wait(timeout=5)

    proc = start()
    try:
        client = call("POST", "/v1/access/clients", {
            "name": "school reader", "allowed_domains": ["school"], "write_policy": "none",
        }, expected=201)
        reader = client["token"]
        records = [{
            "connector": "fixture", "external_id": domain, "domain_id": domain,
            "content_hash": domain, "kind": "note", "title": domain + " notebook",
            "summary": "Seed text", "raw_text": domain + " provenance",
        } for domain in ["school", "personal"]]
        results = call("POST", "/v1/ingest", {"records": records})["results"]
        school, personal = [r["node_id"] for r in results]
        assert all(r["status"] == "unchanged" for r in call(
            "POST", "/v1/ingest", {"records": records})["results"])
        call("GET", f"/v1/nodes/{personal}", token=reader, expected=404)
        call("GET", "/v1/graph?domains=personal", token=reader, expected=403)
        got = call("GET", "/v1/graph", token=reader)
        assert [n["id"] for n in got["nodes"]] == [school]
        check_mcp(str(Path(binary).with_name("recallos-mcp")), origin, reader, school)
        op = {"operations": [{"op": "update_node", "id": school, "title": "My title"}]}
        call("POST", "/v1/batches", op, reader, 403)
        preview = call("POST", "/v1/batches/preview", op)
        assert call("GET", f"/v1/nodes/{school}")["node"]["title"] == "school notebook"
        batch = call("POST", "/v1/batches", dict(op, preview_token=preview["preview_token"]))
        assert call("GET", f"/v1/nodes/{school}")["node"]["user_locked"]
        call("POST", "/v1/batches/" + batch["batch_id"] + "/revert", {})
        assert call("GET", f"/v1/nodes/{school}")["node"]["title"] == "school notebook"
        assert call("GET", "/v1/access/audit")["events"]
        worker = call("POST", "/v1/access/clients", {
            "name": "fixture-worker", "allowed_domains": ["projects"],
            "write_policy": "auto_with_undo"
        }, expected=201)
        check_worker(str(Path(binary).with_name("recallos-pi-browser-bridge")),
                     directory, origin, worker["token"], call)
        rev = call("DELETE", "/v1/access/clients/" + client["client"]["id"], expected=204)
        assert rev is None
        call("GET", "/v1/graph", token=reader, expected=401)
    finally:
        stop(proc)

    proc = start()
    try:
        assert len(call("GET", "/v1/graph")["nodes"]) == 3
        call("GET", "/v1/graph", token=reader, expected=401)
    finally:
        stop(proc)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="recallos-smoke-") as directory:
        run(os.path.abspath(sys.argv[1]), directory)
    print("Hub smoke passed including domain grants, ingest, preview, undo, revocation and restart.")
