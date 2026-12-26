#!/usr/bin/env python3
"""Tables of write and reload times from seogo's call log (docs/config.md, "Call log").

Usage:
    python scripts/call_stats.py --workspace DIR
    python scripts/call_stats.py --workspace DIR --since 2026-01-05T09:00 --until 2026-01-06 --version 0.2.1

Only reads the log. It counts lines whose `workspace` is exactly this folder; calls of
other workspaces on the PC are left out. --since and --until are UTC, like the log.
The log keeps 14 days, so save the table when you need it later.

What the log can and cannot say:
  * Dry runs are known (`args.dry_run`) and counted apart, as are failed calls.
  * Lines after 0.2.1 say whether a write changed anything (`wrote`). Answers that did
    not (approval needed, duplicate, unchanged, a repeated request) are counted apart.
    In older lines they look like real writes.
  * Lines after 0.2.1 name the seogo version (`seogo`). For older ones give it with
    --version and limit the period to it with --since/--until.
  * Calls the command line or a stdio server handed to the server (`client`: "cli", "stdio") have their own row.
  * "running" lines (a call that passed 10 s) name no workspace: one that never
    finished is counted only if the same process logged a line for this workspace.
  * The load on the PC is not logged.
Standard library only.
"""
import argparse
import json
import math
import os
import sys
from pathlib import Path

WRITE_TOOLS = {
    "memory_add", "memory_update", "memory_forget",
    "node_create", "node_update", "node_end", "node_restore", "node_suspend", "node_resume", "node_rename",
    "resource_register", "resource_update", "resource_delete",
    "wiki_page_create", "wiki_page_update", "wiki_page_archive", "wiki_page_move", "wiki_ingest",
    "workspace_keeper",
}
TRANSPORTS = {"http": "server (http)", "http cli": "command line, through the server", "http stdio": "stdio server, through the server", "stdio": "server (stdio)", "call": "command line, on its own"}


def default_log_dir(env=os.environ, platform=sys.platform):
    """The same folder as `seogo` uses (src/calllog.rs)."""
    if env.get("SEOGO_LOG_DIR"):
        return Path(env["SEOGO_LOG_DIR"])
    if env.get("SEOGO_CONFIG_DIR"):
        return Path(env["SEOGO_CONFIG_DIR"]) / "logs"
    if platform == "win32":
        return Path(env["APPDATA"]) / "seogo" / "logs"
    home = Path(env.get("HOME") or Path.home())
    if platform == "darwin":
        return home / "Library" / "Logs" / "seogo"
    return (Path(env["XDG_STATE_HOME"]) if env.get("XDG_STATE_HOME") else home / ".local" / "state") / "seogo" / "logs"


def read_log(folder):
    for p in sorted(Path(folder).glob("calls-*.jsonl")):
        with open(p, encoding="utf-8", errors="replace") as f:
            for line in f:
                try:
                    v = json.loads(line)
                except ValueError:
                    continue  # a line cut short by a crash
                if isinstance(v, dict) and isinstance(v.get("ts"), str):
                    yield v


def percentile(values, p):
    """Nearest-rank percentile."""
    v = sorted(values)
    return v[max(0, math.ceil(p / 100 * len(v)) - 1)] if v else None


def times(values):
    if not values:
        return {"count": 0}
    return {"count": len(values), "median_ms": round(percentile(values, 50), 1), "p95_ms": round(percentile(values, 95), 1), "max_ms": round(max(values), 1)}


def step(line, name):
    return ((line.get("steps") or {}).get(name) or {}).get("ms", 0.0)


def way(line):
    """How a call came in (a key of TRANSPORTS)."""
    t = line.get("transport", "?")
    return f"http {line['client']}" if t == "http" and line.get("client") in ("cli", "stdio") else t


def reload_parts(line):
    """One reload split into parts that add up to its time."""
    graph, sources = step(line, "load.graph"), step(line, "graph.sources")
    relations = step(line, "graph.relations")
    known = {
        "file check": step(line, "snapshot.signature") + step(line, "snapshot.paths"),
        "memory": step(line, "load.memory"),
        "nodes from sources": sources,
        "relations": relations,
        "wiki pages, links, rest of the graph": max(0.0, graph - sources - relations),
    }
    return {**known, "other": max(0.0, line["ms"] - sum(known.values()))}


def collect(lines, names, since=None, until=None, version=None, slow_ms=10000.0):
    """The numbers for the workspace called one of `names` in the log."""
    def empty():
        return {"times": [], "dry_run": 0, "not_written": 0, "failed": {}, "slow": 0}

    writes = {t: empty() for t in TRANSPORTS}
    applies, checks, failed_applies, in_memory = [], 0, 0, []
    incidents, versions, pids, stamps = {}, set(), set(), []
    running, finished = {}, set()
    for v in lines:
        if (since and v["ts"] < since) or (until and v["ts"] >= until):
            continue
        event, tool = v.get("event"), v.get("tool")
        if event == "running" and tool in WRITE_TOOLS:
            running[v.get("call")] = v
            continue
        if v.get("workspace") not in names:
            continue
        stamps.append(v["ts"])
        pids.add(v.get("pid"))
        if v.get("seogo"):
            versions.add(v["seogo"])
        if event == "incident":
            kind = v.get("kind", "?")
            incidents[kind] = incidents.get(kind, 0) + 1
        elif event == "apply":
            if v.get("job") != "files":
                continue
            if v.get("error"):
                failed_applies += 1
            elif v.get("reloaded"):
                applies.append(v)
            else:
                checks += 1
        elif event is None and tool in WRITE_TOOLS:
            finished.add(v.get("call"))
            w = writes.setdefault(way(v), empty())
            w["slow"] += v["ms"] >= slow_ms
            if not v.get("ok"):
                code = (v.get("error") or {}).get("code", "error")
                w["failed"][code] = w["failed"].get(code, 0) + 1
            elif (v.get("args") or {}).get("dry_run") is True:
                w["dry_run"] += 1
            elif v.get("wrote") is False:
                w["not_written"] += 1
            else:
                w["times"].append(v["ms"])
                if "snapshot.in_memory" in (v.get("steps") or {}):
                    in_memory.append(step(v, "snapshot.in_memory"))
    unfinished = sum(1 for call, v in running.items() if call not in finished and v.get("pid") in pids)
    total = sum(v["ms"] for v in applies)
    parts = {}
    for v in applies:
        for name, ms in reload_parts(v).items():
            parts.setdefault(name, []).append(ms)
    return {
        "version": version or ", ".join(sorted(versions)) or "unknown",
        "from": min(stamps, default=None),
        "to": max(stamps, default=None),
        "lines": len(stamps),
        "slow_ms": slow_ms,
        "writes": {t: {**times(w["times"]), "dry_run": w["dry_run"], "not_written": w["not_written"], "failed": w["failed"], "slow": w["slow"]} for t, w in writes.items()},
        "unfinished_writes": unfinished,
        "reloads": {**times([v["ms"] for v in applies]), "slow": sum(v["ms"] >= slow_ms for v in applies), "failed": failed_applies, "checks_without_change": checks},
        "reload_parts": {n: {"median_ms": round(percentile(ms, 50), 1), "share": round(sum(ms) / total, 3) if total else 0} for n, ms in parts.items()},
        "in_memory": times(in_memory),
        "incidents": incidents,
    }


def render(s):
    def row(*cells):
        return "| " + " | ".join(str(c) for c in cells) + " |"

    def nums(t):
        return [t["count"], *(t.get(k, "-") for k in ("median_ms", "p95_ms", "max_ms"))]

    def failures(f):
        return str(sum(f.values())) + (" (" + ", ".join(f"{c} {n}" for c, n in sorted(f.items())) + ")" if f else "")

    slow = f"{s['slow_ms'] / 1000:g} s or more"
    out = [f"seogo {s['version']}, {s['from']} to {s['to']} (UTC), {s['lines']} log lines", ""]
    out += [row("", "count", "median ms", "p95 ms", "max ms", slow, "dry runs", "nothing to write", "failed"), row(*["---"] * 9)]
    for t, w in s["writes"].items():
        out.append(row(f"writes, {TRANSPORTS.get(t, t)}", *nums(w), w["slow"], w["dry_run"], w["not_written"], failures(w["failed"])))
    r = s["reloads"]
    out.append(row("reloads of outside changes", *nums(r), r["slow"], "-", "-", r["failed"]))
    out.append(row("rebuilds in memory, per write", *nums(s["in_memory"]), "-", "-", "-", "-"))
    out += ["", f"Times are of writes that changed something; the \"{slow}\" column counts every request."]
    out.append(f"Writes that never finished: {s['unfinished_writes']}. Checks that found no change: {r['checks_without_change']}.")
    i = s["incidents"]
    others = sum(n for k, n in i.items() if k != "timeout")
    out.append(f"Reported by clients (seogo log-incident): {i.get('timeout', 0)} timeouts, {others} errors.")
    if s["reload_parts"]:
        out += ["", row("part of a reload", "median ms", "share of all reload time"), row(*["---"] * 3)]
        out += [row(n, p["median_ms"], f"{100 * p['share']:.0f}%") for n, p in s["reload_parts"].items()]
    return "\n".join(out)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--workspace", required=True, help="the workspace folder")
    ap.add_argument("--log-dir", type=Path, help="call log folder (default: where seogo writes it)")
    ap.add_argument("--since", help="UTC time, such as 2026-01-05T09:00 (included)")
    ap.add_argument("--until", help="UTC time (not included)")
    ap.add_argument("--version", help="seogo version of the period, for the report")
    ap.add_argument("--slow-ms", type=float, default=10000)
    ap.add_argument("--json", action="store_true", help="print JSON instead of tables")
    a = ap.parse_args(argv)
    names = {a.workspace, str(Path(a.workspace).resolve())}
    s = collect(read_log(a.log_dir or default_log_dir()), names, a.since, a.until, a.version, a.slow_ms)
    if not s["lines"]:
        sys.exit("the call log has no line for this workspace and period")
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    print(json.dumps(s, indent=1, ensure_ascii=False) if a.json else render(s))
    return 0


if __name__ == "__main__":
    sys.exit(main())
