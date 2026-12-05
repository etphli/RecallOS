"""Exercise the installed hub binary over HTTP using a disposable database."""
import json
import os
from pathlib import Path
import signal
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
        request(5, "tools/call", {"name": "recall_search", "arguments": {"query": "bursary"}}),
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
    related = replies[5]["result"]["structuredContent"]["results"]
    assert [row["node"]["id"] for row in related] == [school_id], related
    assert related[0]["sources"][0]["raw_text"] == "Review scholarship eligibility"


def check_worker(binary, directory, origin, token, call, restart):
    directory = Path(directory)
    root = directory / "documents"
    root.mkdir()
    old_file = root / "journal.md"
    old_file.write_text("Replace the car battery before winter.", encoding="utf-8")
    token_file = directory / "worker-token"
    token_file.touch(mode=0o600)
    token_file.write_text(token)

    def config(device, source):
        path = directory / (device + ".json")
        path.write_text(json.dumps({
            "hub": origin, "hub_token_file": str(token_file), "domain": "projects",
            "device": device, "state_dir": str(directory / (device + "-state")),
            "source": source,
        }))
        return [binary, "run", str(path)]

    def worker(device):
        return next((row for row in call("GET", "/v1/connectors")["workers"]
                     if row["device"] == device), None)

    def wait_for(device, check):
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            row = worker(device)
            if row and check(row):
                return row
            time.sleep(0.1)
        raise AssertionError(f"Worker {device} did not reach the expected state: {worker(device)}")

    file_worker = config("fixture", {"type": "local_fs", "root": str(root), "root_id": "sample-docs"})
    for _ in range(2):
        subprocess.run(file_worker + ["--once"], check=True, timeout=20)
    graph = call("GET", "/v1/graph?domains=projects")
    assert len(graph["nodes"]) == 1, graph
    old_id = graph["nodes"][0]["id"]
    related = call("GET", "/v1/search?q=automobile&domains=projects&kinds=file", token=token)["results"]
    assert [row["node"]["id"] for row in related] == [old_id], related
    evidence = related[0]["sources"][0]
    assert evidence["connector"] == "local_fs" and evidence["raw_uri"].endswith("/journal.md")
    assert evidence["raw_text"] == "Replace the car battery before winter."
    assert worker("fixture")["last_run"]["status"] == "connected"
    call("POST", "/v1/connectors/local_fs/sync", {"device": "fixture"}, expected=409)
    settings = "/v1/connectors/local_fs/settings"
    call("PUT", settings, {"device": "fixture", "domain_id": "personal"}, token=token, expected=403)
    call("PUT", settings, {"device": "fixture", "domain_id": "school"}, expected=403)
    call("PUT", settings, {"device": "fixture", "domain_id": "personal"})
    old_file.write_text("Updated synthetic integration fixture", encoding="utf-8")
    (root / "new.md").write_text("New synthetic integration fixture", encoding="utf-8")
    subprocess.run(file_worker + ["--once"], check=True, timeout=20)
    original = call("GET", "/v1/nodes/" + old_id)
    assert original["node"]["domain_id"] == "projects"
    assert original["sources"][0]["domain_hint"] == "projects"
    assert original["sources"][0]["raw_text"] == "Updated synthetic integration fixture"
    assert call("GET", "/v1/search?q=automobile&domains=projects", token=token)["results"] == []
    personal = call("GET", "/v1/graph?domains=personal")["nodes"]
    assert any(node["title"] == "new.md" for node in personal)
    assert all(node["id"] != old_id for node in personal)

    note = directory / "note.md"
    note.write_text("# Scheduled fixture", encoding="utf-8")
    other = directory / "other.md"
    other.write_text("# Other instance", encoding="utf-8")
    subprocess.run(config("notes-once", {"type": "onenote_export", "path": str(other)}) + ["--once"],
                   check=True, timeout=20)
    single_run = worker("notes-once")["last_run"]
    continuous = subprocess.Popen(config("notes-service", {"type": "onenote_export", "path": str(note)}))
    try:
        row = wait_for("notes-service", lambda w: w["online"] and w["last_run"])
        assert row["last_run"]["status"] == "connected"
        run_at = row["last_run"]["finished_at"]
        request = "/v1/connectors/onenote/sync"
        target = {"device": "notes-service"}
        call("POST", request, target, token=token, expected=403)
        continuous.send_signal(signal.SIGSTOP)
        try:
            assert call("POST", request, target, expected=202)["activity"] == "queued"
            call("POST", request, target, expected=409)
            restart()
            assert worker("notes-service")["activity"] == "queued"
        finally:
            continuous.send_signal(signal.SIGCONT)
        row = wait_for("notes-service", lambda w: w["last_run"]["finished_at"] != run_at)
        assert row["last_run"]["status"] == "connected" and row["activity"] == "idle"
        assert worker("notes-once")["last_run"] == single_run

        note.unlink()
        call("POST", request, target, expected=202)
        row = wait_for("notes-service", lambda w: w["last_run"]["status"] == "error")
        assert row["last_run"]["message"] and row["activity"] == "idle"
    finally:
        continuous.terminate()
        continuous.wait(timeout=5)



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

    def start(*options):
        proc = subprocess.Popen(command + ["serve", "--bind", f"127.0.0.1:{port}", *options])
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

    def restart():
        nonlocal proc
        stop(proc)
        proc = start()

    try:
        client = call("POST", "/v1/access/clients", {
            "name": "school reader", "allowed_domains": ["school"], "write_policy": "none",
        }, expected=201)
        reader = client["token"]
        records = [{
            "connector": "fixture", "external_id": domain, "domain_id": domain,
            "content_hash": domain, "kind": "note", "title": domain + " notebook",
            "summary": "Seed text", "raw_text": "Review scholarship eligibility",
        } for domain in ["school", "personal"]]
        results = call("POST", "/v1/ingest", {"records": records})["results"]
        school, personal = [r["node_id"] for r in results]
        assert all(r["status"] == "unchanged" for r in call(
            "POST", "/v1/ingest", {"records": records})["results"])
        call("GET", f"/v1/nodes/{personal}", token=reader, expected=404)
        call("GET", "/v1/graph?domains=personal", token=reader, expected=403)
        got = call("GET", "/v1/graph", token=reader)
        assert [n["id"] for n in got["nodes"]] == [school]
        related = call("POST", "/v1/search", {"query": "bursary"}, reader)["results"]
        assert [row["node"]["id"] for row in related] == [school], related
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
            "name": "fixture-worker", "allowed_domains": ["projects", "personal"],
            "write_policy": "auto_with_undo"
        }, expected=201)
        check_worker(str(Path(binary).with_name("recallos-pi-browser-bridge")),
                     directory, origin, worker["token"], call, restart)
        assert call("GET", "/v1/connectors", token=reader)["workers"] == []
        rev = call("DELETE", "/v1/access/clients/" + client["client"]["id"], expected=204)
        assert rev is None
        call("GET", "/v1/graph", token=reader, expected=401)
    finally:
        stop(proc)

    proc = start()
    try:
        assert len(call("GET", "/v1/graph")["nodes"]) == 6
        persisted = call("GET", "/v1/search?q=bursary&domains=school")["results"]
        assert [row["node"]["id"] for row in persisted] == [school], persisted
        call("GET", "/v1/graph", token=reader, expected=401)
        auto = call("POST", "/v1/access/clients", {
            "name": "Automatic links", "allowed_domains": ["school"],
            "write_policy": "auto_with_undo",
        }, expected=201)
        records = [{
            "connector": "fixture", "external_id": "link-target-" + domain,
            "domain_id": domain, "kind": "note", "content_hash": "target",
            "title": "Velocity Calibrations",
        } for domain in ["school", "personal"]] + [{
            "connector": "fixture", "external_id": "link-from-" + domain,
            "domain_id": domain, "kind": "note", "content_hash": "reference",
            "title": "Run sheet", "raw_text": "Use Velocity Calibrations for these readings.",
        } for domain in ["school", "personal"]]
        targets = call("POST", "/v1/ingest", {"records": records})["results"]
        assert call("GET", "/v1/graph")["edges"] == []
    finally:
        stop(proc)

    options = ["--without-codex", "--auto-link-client-id", auto["client"]["id"]]
    proc = start(*options)
    try:
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            edges = call("GET", "/v1/graph")["edges"]
            if edges:
                break
            time.sleep(0.05)
        assert len(edges) == 1, edges
        edge = edges[0]
        assert edge["relation"] == "MENTIONS"
        assert edge["from_node_id"] == targets[2]["node_id"]
        assert edge["to_node_id"] == targets[0]["node_id"]
        assert edge["source_id"] == targets[2]["source_id"]
        updated = dict(records[2], links_complete=True, content_hash="updated-reference",
                       raw_text=records[2]["raw_text"] + " New footer.")
        call("POST", "/v1/ingest", {"records": [updated]})
        assert call("GET", "/v1/graph")["edges"] == [edge]
        call("POST", "/v1/batches/" + edge["id"] + "/revert", {})
        assert call("GET", "/v1/graph")["edges"] == []
        new_reference = dict(records[2], external_id="link-after-restart", title="Second run sheet")
        new_node = call("POST", "/v1/ingest", {"records": [new_reference]})["results"][0]
    finally:
        stop(proc)

    proc = start(*options)
    try:
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            edges = call("GET", "/v1/graph")["edges"]
            if edges:
                break
            time.sleep(0.05)
        assert [link["from_node_id"] for link in edges] == [new_node["node_id"]], edges
        call("DELETE", "/v1/access/clients/" + auto["client"]["id"], expected=204)
    finally:
        stop(proc)

    proc = start(*options)
    try:
        assert call("GET", "/v1/graph")["edges"] == edges
    finally:
        stop(proc)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="recallos-smoke-") as directory:
        run(os.path.abspath(sys.argv[1]), directory)
    print("Hub smoke passed, including REST and MCP search, connector ingest, automatic links, and restart.")
