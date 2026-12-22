#!/usr/bin/env python3
"""Time a fixed mix of writes against a copy of a workspace.

Usage:
    python scripts/bench_writes.py --workspace COPY --seogo EXE --owner ID --room ROOM
    python scripts/bench_writes.py ... --mode call --count 20

It writes for real (memory entries, new wiki pages, edits of the pages it made),
so run it on a copy, never on a workspace people use. It refuses a workspace that
has a git remote unless --allow-remote is given.

  --mode http   (default) through the running HTTP server of the workspace, over
                one MCP connection; the time is what the client waits
  --mode call   one `seogo call` process per write; the time includes its start. It goes
                through the server when one runs for the workspace

The server and this script must see the same SEOGO_CONFIG_DIR, SEOGO_STATE_DIR and
SEOGO_LOG_DIR. Requests go one after another. The mix and its order are the same for
the same --count, --mix and --seed. Times cover every request, failed ones included.
Standard library only. Exit 1 when more than --max-over percent of the requests took
longer than --limit-ms or failed.
"""
import argparse
import http.client
import json
import math
import os
import random
import subprocess
import sys
import time
from pathlib import Path
from urllib.parse import urlsplit

KINDS = {"memory": "memory_add", "create": "wiki_page_create", "update": "wiki_page_update"}


def percentile(values, p):
    """Nearest-rank percentile."""
    v = sorted(values)
    return v[max(0, math.ceil(p / 100 * len(v)) - 1)] if v else None


def parse_mix(text):
    mix = {}
    for part in text.split(","):
        kind, _, weight = part.partition("=")
        if kind not in KINDS or not weight.isdigit():
            raise argparse.ArgumentTypeError(f"use {','.join(k + '=N' for k in KINDS)}")
        mix[kind] = int(weight)
    if not sum(mix.values()):
        raise argparse.ArgumentTypeError("every weight is 0")
    return mix


def plan(count, mix, seed):
    """`count` kinds in the ratio of `mix`, in an order fixed by `seed`."""
    unit = [k for k, n in mix.items() for _ in range(n)]
    kinds = [unit[i % len(unit)] for i in range(count)]
    random.Random(seed).shuffle(kinds)
    return kinds


def body(run, n, size):
    line = f"Benchmark text {run} request {n}: plain words that fill a page of a realistic size.\n"
    return (line * (size // len(line) + 1))[:size].rstrip() + "\n"


def error_code(text):
    """The code of seogo's `{"error": {"code": ...}}`, else "error"."""
    try:
        return json.loads(text)["error"]["code"]
    except (ValueError, KeyError, TypeError):
        return "error"


class HttpClient:
    """One MCP session over streamable HTTP. `call` returns None or an error code."""

    def __init__(self, url, timeout):
        u = urlsplit(url)
        self.host, self.path, self.timeout = u.netloc, u.path, timeout
        self.conn, self.session, self.n = None, None, 0

    def connect(self):
        self.close()
        self.conn, self.session = http.client.HTTPConnection(self.host, timeout=self.timeout), None
        self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "1"}})
        self.rpc("notifications/initialized", None, notify=True)

    def close(self):
        if self.conn:
            self.conn.close()
        self.conn = None

    def rpc(self, method, params, notify=False):
        msg = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        if not notify:
            self.n += 1
            msg["id"] = self.n
        head = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}
        if self.session:
            head["Mcp-Session-Id"] = self.session
        self.conn.request("POST", self.path, json.dumps(msg).encode(), head)
        r = self.conn.getresponse()
        self.session = r.getheader("Mcp-Session-Id") or self.session
        if r.status >= 400:
            r.read()
            raise OSError(f"HTTP {r.status}")
        answer = None
        if "text/event-stream" in (r.getheader("Content-Type") or ""):
            for line in r:
                if line.startswith(b"data:") and line[5:].strip():
                    m = json.loads(line[5:])
                    if m.get("id") == msg.get("id"):
                        answer = m
                        break
            r.read()
        else:
            text = r.read()
            answer = json.loads(text) if text.strip() else None
        if not notify and answer is None:
            raise OSError("no answer")
        return answer

    def call(self, tool, args):
        try:
            if not self.conn:
                self.connect()
            a = self.rpc("tools/call", {"name": tool, "arguments": args})
        except (OSError, http.client.HTTPException, ValueError) as e:
            self.close()  # the next request connects again
            return "timeout" if isinstance(e, TimeoutError) else "connection"
        if "error" in a:
            return "protocol"
        r = a["result"]
        return error_code(r["content"][0]["text"]) if r.get("isError") else None


class CallClient:
    """One `seogo call` process per request."""

    def __init__(self, seogo, workspace, timeout):
        self.cmd, self.timeout = [seogo, "--workspace", str(workspace), "call"], timeout

    def call(self, tool, args):
        try:
            p = subprocess.run([*self.cmd, tool, "--json", "-"], input=json.dumps(args).encode(), capture_output=True, timeout=self.timeout)
        except subprocess.TimeoutExpired:
            return "timeout"
        if p.returncode == 0:
            return None
        codes = [error_code(o.decode("utf-8", "replace")) for o in (p.stdout, p.stderr)]
        return next((c for c in codes if c != "error"), "error")


def summarize(rows, limit_ms):
    """Counts and times of [(kind, ms, error or None)], per kind and in total."""
    out = {}
    for kind in ["all", *KINDS]:
        some = [r for r in rows if kind in ("all", r[0])]
        if not some:
            continue
        ms = [r[1] for r in some]
        errors = {}
        for r in some:
            if r[2]:
                errors[r[2]] = errors.get(r[2], 0) + 1
        out[kind] = {
            "count": len(some),
            "median_ms": round(percentile(ms, 50), 1),
            "p95_ms": round(percentile(ms, 95), 1),
            "max_ms": round(max(ms), 1),
            "over_limit": sum(m > limit_ms for m in ms),
            "failed": sum(errors.values()),
            "over_or_failed": sum(r[1] > limit_ms or r[2] is not None for r in some),
            "errors": errors,
        }
    return out


def table(summary, limit_ms):
    rows = [["writes", "count", "median ms", "p95 ms", "max ms", f"over {limit_ms:g} ms", "failed"]]
    for kind, s in summary.items():
        failed = str(s["failed"]) + (" (" + ", ".join(f"{k} {n}" for k, n in sorted(s["errors"].items())) + ")" if s["errors"] else "")
        rows.append([kind, str(s["count"]), str(s["median_ms"]), str(s["p95_ms"]), str(s["max_ms"]), f"{s['over_limit']} ({100 * s['over_limit'] / s['count']:.1f}%)", failed])
    rows.insert(1, ["---"] * len(rows[0]))
    return "\n".join("| " + " | ".join(r) + " |" for r in rows)


def has_remote(workspace):
    p = subprocess.run(["git", "-C", str(workspace), "remote"], capture_output=True, text=True)
    return p.returncode == 0 and bool(p.stdout.strip())


def server_url(seogo, workspace, port):
    """The MCP URL with its token, from `seogo token`. Never print it."""
    p = subprocess.run([seogo, "--workspace", str(workspace), "token"], capture_output=True, text=True, encoding="utf-8")
    url = next((w for w in p.stdout.split() if w.startswith("http://")), None)
    if p.returncode or not url:
        sys.exit("`seogo token` gave no server URL")
    u = urlsplit(url)
    return u._replace(netloc=f"127.0.0.1:{port or u.port}").geturl()


def server_health(url, timeout):
    u = urlsplit(url)
    c = http.client.HTTPConnection(u.netloc, timeout=timeout)
    try:
        c.request("GET", u.path.replace("/mcp/", "/health/", 1))
        return json.loads(c.getresponse().read())
    except (OSError, ValueError):
        sys.exit(f"no seogo server answers on {u.netloc}")
    finally:
        c.close()


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--workspace", required=True, type=Path, help="the copy to write into")
    ap.add_argument("--seogo", default="seogo", help="the seogo executable (full path of the build to test)")
    ap.add_argument("--mode", choices=["http", "call"], default="http")
    ap.add_argument("--count", type=int, default=200, help="timed writes (default 200)")
    ap.add_argument("--mix", type=parse_mix, default="memory=2,create=1,update=2", help="ratio of the writes (default memory=2,create=1,update=2)")
    ap.add_argument("--owner", help="node id that gets the memory entries (needed while the mix has memory)")
    ap.add_argument("--room", required=True)
    ap.add_argument("--actor", default="bench")
    ap.add_argument("--dir", help="subfolder for the new pages, under the wiki page_dir")
    ap.add_argument("--page-bytes", type=int, default=4000, help="size of a page body (default 4000)")
    ap.add_argument("--pages", type=int, default=5, help="pages made first, not timed, for the edits (default 5)")
    ap.add_argument("--pause-ms", type=float, default=0, help="wait between requests (default 0)")
    ap.add_argument("--port", type=int, help="server port when it is not the configured one")
    ap.add_argument("--limit-ms", type=float, default=1000)
    ap.add_argument("--max-over", type=float, default=5, help="percent of requests that may be over the limit or fail (default 5)")
    ap.add_argument("--timeout", type=float, default=120, help="seconds to wait for one answer")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--label", default="", help="free text for the report, such as the load on the PC")
    ap.add_argument("--json", type=Path, help="also write the summary and every time to this file")
    ap.add_argument("--allow-remote", action="store_true", help="write even though the workspace has a git remote")
    a = ap.parse_args(argv)
    if a.count < 1 or a.pages < 1:
        ap.error("--count and --pages must be 1 or more")
    if a.mix.get("memory") and not a.owner:
        ap.error("--owner is needed for memory entries (or leave memory out of --mix)")
    root = a.workspace.resolve()
    if has_remote(root) and not a.allow_remote:
        sys.exit("this workspace has a git remote, so it may be the real one; use a copy without a remote, or --allow-remote")
    if a.mode == "http":
        url = server_url(a.seogo, root, a.port)
        health = server_health(url, a.timeout)
        if not os.path.samefile(health["workspace"], root):
            sys.exit("the server on this port serves another workspace")
        version, client = health["version"], HttpClient(url, a.timeout)
    else:
        version = subprocess.run([a.seogo, "--version"], capture_output=True, text=True, check=True).stdout.split()[-1]
        client = CallClient(a.seogo, root, a.timeout)

    run = f"{int(time.time()):x}"
    who = {"room": a.room, "actor": a.actor}
    pages = []

    def request(kind, n):
        if kind == "memory":
            return {**who, "id": a.owner, "text": f"Benchmark fact {run} number {n}"}
        if kind == "create":
            title = f"Bench {run} {n}"
            return {**who, "title": title, "slug": f"bench-{run}-{n}", "text": body(run, n, a.page_bytes), **({"dir": a.dir} if a.dir else {})}
        return {**who, "id": pages[n % len(pages)], "text": body(run, n, a.page_bytes), "body_only": True}

    def send(kind, n):
        args = request(kind, n)
        start = time.perf_counter()
        error = client.call(KINDS[kind], args)
        ms = (time.perf_counter() - start) * 1000
        if kind == "create" and not error:
            pages.append(args["title"])
        return kind, ms, error

    # a page to edit must exist, and the first request also opens the connection
    for i in range(a.pages if a.mix.get("update") else 1):
        kind, _, error = send("create" if a.mix.get("update") or a.mix.get("create") else "memory", -1 - i)
        if error:
            sys.exit(f"the first {KINDS[kind]} failed: {error}")
    started, clock = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), time.perf_counter()
    rows = []
    for n, kind in enumerate(plan(a.count, a.mix, a.seed)):
        rows.append(send(kind, n))
        time.sleep(a.pause_ms / 1000)
    seconds = round(time.perf_counter() - clock, 1)

    summary = summarize(rows, a.limit_ms)
    bad = 100 * summary["all"]["over_or_failed"] / len(rows)
    ok = bad <= a.max_over
    print(f"seogo {version}, {a.mode}, {len(rows)} writes in {seconds} s from {started}" + (f", {a.label}" if a.label else ""))
    print(table(summary, a.limit_ms))
    print(f"{'pass' if ok else 'FAIL'}: {bad:.1f}% over {a.limit_ms:g} ms or failed (at most {a.max_over:g}%)")
    if a.json:
        report = {
            "version": version, "mode": a.mode, "label": a.label, "started": started, "seconds": seconds, "mix": a.mix, "seed": a.seed,
            "page_bytes": a.page_bytes, "pause_ms": a.pause_ms, "limit_ms": a.limit_ms, "max_over": a.max_over, "pass": ok, "summary": summary,
            "requests": [{"kind": k, "ms": round(ms, 1), "error": e} for k, ms, e in rows],
        }
        a.json.write_text(json.dumps(report, indent=1) + "\n", encoding="utf-8")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
