#!/usr/bin/env python3
"""Tests for scripts/bench_writes.py and scripts/call_stats.py (standard library only).

    python scripts/test_bench.py
"""
import contextlib
import io
import json
import re
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import bench_writes  # noqa: E402
import call_stats  # noqa: E402


class FakeServer(BaseHTTPRequestHandler):
    """Enough of an MCP server: a session, then one answer per request."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def do_POST(self):
        m = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if m["method"] != "initialize" and self.headers.get("Mcp-Session-Id") != "s1":
            return self.answer(404, b"")
        if "id" not in m:
            return self.answer(202, b"")
        result = {}
        if m["method"] == "tools/call":
            bad = m["params"]["arguments"].get("id") == "bad"
            text = json.dumps({"error": {"code": "busy", "message": "x"}} if bad else {"ok": True})
            result = {"content": [{"type": "text", "text": text}], "isError": bad}
        event = json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": result})
        self.answer(200, f"data:\n\ndata: {event}\n\n".encode(), "text/event-stream")

    def answer(self, status, data, kind="text/plain"):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Mcp-Session-Id", "s1")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class BenchWritesTest(unittest.TestCase):
    def test_plan_keeps_the_ratio_and_the_order(self):
        mix = bench_writes.parse_mix("memory=2,create=1,update=2")
        a = bench_writes.plan(200, mix, 1)
        self.assertEqual(a, bench_writes.plan(200, mix, 1))
        self.assertEqual([a.count(k) for k in ("memory", "create", "update")], [80, 40, 80])

    def test_summary_counts_slow_and_failed_requests(self):
        rows = [("memory", float(i), None) for i in range(1, 99)] + [("create", 1500.0, None), ("create", 5000.0, "not_accepted")]
        s = bench_writes.summarize(rows, 1000)
        self.assertEqual((s["all"]["median_ms"], s["all"]["p95_ms"], s["all"]["max_ms"]), (50.0, 95.0, 5000.0))
        self.assertEqual((s["all"]["over_limit"], s["all"]["failed"], s["all"]["over_or_failed"]), (2, 1, 2))
        self.assertEqual(s["create"]["errors"], {"not_accepted": 1})
        self.assertNotIn("update", s)
        self.assertIn("| 2 (2.0%) | 1 (not_accepted 1) |", bench_writes.table(s, 1000))

    def test_http_client_reads_answers_and_errors(self):
        server = ThreadingHTTPServer(("127.0.0.1", 0), FakeServer)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            c = bench_writes.HttpClient(f"http://127.0.0.1:{server.server_port}/mcp/t", 10)
            self.assertIsNone(c.call("memory_add", {"id": "a"}))
            self.assertEqual(c.call("memory_add", {"id": "bad"}), "busy")
            self.assertIsNone(c.call("memory_add", {"id": "a"}))
            c.close()
        finally:
            server.shutdown()
            server.server_close()
        self.assertEqual(c.call("memory_add", {"id": "a"}), "connection")

    def test_refuses_a_workspace_with_a_git_remote(self):
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["git", "init", "-q", d], check=True)
            subprocess.run(["git", "-C", d, "remote", "add", "origin", "https://example.com/x"], check=True)
            with self.assertRaises(SystemExit) as e:
                bench_writes.main(["--workspace", d, "--owner", "a", "--room", "r", "--seogo", "not-run"])
            self.assertIn("git remote", str(e.exception))


def call(tool="memory_add", ms=100.0, ok=True, transport="http", ws="/w", **more):
    return {"ts": "2026-01-05T10:00:00.000Z", "call": f"c{ms}", "tool": tool, "ms": ms, "ok": ok, "transport": transport, "pid": 7, "workspace": ws, "args": {}, **more}


class CallStatsTest(unittest.TestCase):
    def collect(self, lines, **kw):
        return call_stats.collect(lines, {"/w"}, **kw)

    def test_counts_only_this_workspace_and_real_writes(self):
        s = self.collect([
            call(ms=100.0), call(ms=300.0), call(ms=12000.0),
            call(ms=1.0, ws="/w2"), call(ms=1.0, ws="/w/sub"),
            call(tool="node_get", ms=1.0),
            call(ms=5.0, args={"dry_run": True}), call(ms=6.0, args={"dry_run": False}),
            call(ms=7.0, ok=False, error={"code": "busy"}),
            call(ms=900.0, transport="call"),
        ])
        http = s["writes"]["http"]
        self.assertEqual((http["count"], http["dry_run"], http["failed"], http["slow"], http["max_ms"]), (4, 1, {"busy": 1}, 1, 12000.0))
        self.assertEqual(s["writes"]["call"]["count"], 1)

    def test_new_lines_say_who_called_and_what_was_written(self):
        s = self.collect([
            call(ms=100.0), call(ms=200.0, client="cli", wrote=True, seogo="1.2.4"),
            call(ms=1.0, client="cli", wrote=False), call(ms=2.0, client="cli", wrote=False, args={"dry_run": True}),
            call(ms=300.0, transport="call", client="cli", wrote=True), call(ms=400.0, client="stdio", wrote=True),
        ])
        w = s["writes"]
        self.assertEqual([w[t]["count"] for t in ("http", "http cli", "http stdio", "call")], [1, 1, 1, 1])
        self.assertEqual((w["http cli"]["not_written"], w["http cli"]["dry_run"], w["http cli"]["max_ms"]), (1, 1, 200.0))
        self.assertIn("| writes, command line, through the server | 1 | 200.0 |", call_stats.render(s))

    def test_period_and_version(self):
        s = self.collect([call(ts="2026-01-05T09:59:59Z"), call(), call(ts="2026-01-05T11:00:00Z")], since="2026-01-05T10:00", until="2026-01-05T11:00", version="1.2.3")
        self.assertEqual((s["lines"], s["version"]), (1, "1.2.3"))
        self.assertEqual(self.collect([call(seogo="1.2.4")])["version"], "1.2.4")

    def test_reloads_are_split_into_parts(self):
        steps = {"snapshot.signature": 20, "load.memory": 5, "graph.sources": 30, "graph.relations": 1, "load.graph": 70, "snapshot.reload": 76}
        apply = {"ts": "2026-01-05T10:00:00Z", "event": "apply", "job": "files", "ms": 100.0, "pid": 7, "workspace": "/w"}
        s = self.collect([
            {**apply, "reloaded": True, "steps": {k: {"ms": float(v), "n": 1} for k, v in steps.items()}},
            {**apply, "reloaded": False}, {**apply, "reloaded": True, "error": {"code": "load"}}, {**apply, "job": "memory_sync"},
        ])
        self.assertEqual((s["reloads"]["count"], s["reloads"]["checks_without_change"], s["reloads"]["failed"]), (1, 1, 1))
        self.assertEqual([p["median_ms"] for p in s["reload_parts"].values()], [20.0, 5.0, 30.0, 1.0, 39.0, 5.0])

    def test_incidents_and_calls_that_never_finished(self):
        run = {"ts": "2026-01-05T10:00:00Z", "event": "running", "tool": "memory_add", "pid": 7}
        inc = {"ts": "2026-01-05T10:00:00Z", "event": "incident", "tool": "memory_add", "kind": "timeout", "workspace": "/w"}
        s = self.collect([call(ms=100.0), {**run, "call": "c100.0"}, {**run, "call": "lost"}, {**run, "call": "other", "pid": 8}, inc, {**inc, "workspace": "/w2"}])
        self.assertEqual((s["unfinished_writes"], s["incidents"]), (1, {"timeout": 1}))

    def test_reads_every_part_and_skips_broken_lines(self):
        with tempfile.TemporaryDirectory() as d:
            Path(d, "calls-2026-01-05.jsonl").write_text(json.dumps(call()) + '\n{"ts": "2026-', encoding="utf-8")
            Path(d, "calls-2026-01-05.1.jsonl").write_text(json.dumps(call()) + "\n[]\n", encoding="utf-8")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                call_stats.main(["--workspace", "/w", "--log-dir", d])
            self.assertIn("| writes, server (http) | 2 | 100.0 |", out.getvalue())

    def test_log_folder_follows_seogo(self):
        f = call_stats.default_log_dir
        self.assertEqual(f({"SEOGO_LOG_DIR": "/l", "SEOGO_CONFIG_DIR": "/c"}, "linux"), Path("/l"))
        self.assertEqual(f({"SEOGO_CONFIG_DIR": "/c"}, "linux"), Path("/c/logs"))
        self.assertEqual(f({"APPDATA": "/a"}, "win32"), Path("/a/seogo/logs"))
        self.assertEqual(f({"HOME": "/h"}, "linux"), Path("/h/.local/state/seogo/logs"))

    def test_write_tools_match_the_server(self):
        src = (HERE.parent / "src" / "server.rs").read_text(encoding="utf-8")
        tools = re.findall(r"#\[tool\(.*?read_only_hint = (true|false).*?\n    (?:async )?fn (\w+)", src, re.S)
        # a flush saves earlier writes; its time would hide what a write takes.
        # write_resolve and workspace_undo list and show as often as they write
        self.assertEqual({n for ro, n in tools if ro == "false"} - {"workspace_flush", "write_resolve", "workspace_undo"}, call_stats.WRITE_TOOLS)


if __name__ == "__main__":
    unittest.main()
