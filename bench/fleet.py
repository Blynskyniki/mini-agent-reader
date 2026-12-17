"""Loopback-only MAR fleet, viewer and long-lived interaction benchmark."""

import argparse
import concurrent.futures
import json
import math
import os
import secrets
import socket
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path
from urllib.request import Request, urlopen

from session import Site, ThreadingHTTPServer


class Pages(Site):
    react = None

    def do_GET(self):
        if self.path not in ("/manual", "/react", "/shop", "/react.js", "/fields"):
            return super().do_GET()
        if self.path == "/manual":
            html = (
                "<article><h1>Reference</h1>"
                + "".join(
                    f"<p>Chapter {i}. The reader runs a page and extracts its content.</p>"
                    for i in range(100)
                )
                + "</article>"
            )
        elif self.path == "/fields":
            html = '<body><form><label for="q">Search</label><input id="q" required><button type="button">Apply</button></form></body>'
        elif self.path == "/react":
            html = '<body><div id="app"></div><script src="/react.js"></script></body>'
        elif self.path == "/react.js":
            html = self.react
        else:
            html = '<body><button onclick="this.textContent=String(Number(this.textContent)+1)">0</button><input placeholder="Search"></body>'
        self.send_response(200)
        self.send_header(
            "Content-Type",
            "application/javascript"
            if self.path.endswith(".js")
            else "text/html; charset=utf-8",
        )
        self.end_headers()
        self.wfile.write(html.encode())


def address():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return f"127.0.0.1:{sock.getsockname()[1]}"


def report(rows):
    ordered = sorted(rows)
    return {
        f"p{q}": round(ordered[math.ceil(q * len(rows) / 100) - 1], 3)
        for q in (50, 95, 99)
    }


def memory(pid):
    lines = subprocess.check_output(
        ["ps", "-Ao", "pid,ppid,rss"], text=True
    ).splitlines()[1:]
    rss = [int(s.split()[2]) for s in lines if s.split()[1] == str(pid)]
    return {
        "processes": len(rss),
        "rss_sum_kib": sum(rss),
        "rss_median_kib": statistics.median(rss) if rss else 0,
    }


def emit(**data):
    print(json.dumps(data), flush=True)


def run(args, site, server, host, token):
    def api(path, cmd=None, method=None):
        data = json.dumps(cmd).encode() if cmd is not None else None
        req = Request(
            "http://" + host + path,
            data,
            headers={
                "Authorization": "Bearer " + token,
                "Content-Type": "application/json",
            },
            method=method,
        )
        with urlopen(req, timeout=45) as res:
            return json.load(res)

    for _ in range(100):
        if server.poll() is not None:
            raise RuntimeError("cloud failed to start")
        try:
            api("/metrics")
            break
        except OSError:
            time.sleep(0.05)
    paths = ["shop", "manual", "react"] if args.mode == "mixed" else [args.mode]

    def open_session(i):
        lease = api("/sessions", {})
        path = "/sessions/" + lease["session"]
        kind = paths[i % len(paths)]
        start = time.monotonic()
        result = api(
            path, {"op": "open", "url": f"http://127.0.0.1:{site.server_port}/" + kind}
        )
        elapsed = (time.monotonic() - start) * 1000
        if kind == "manual":
            assert any(r["name"] == "Reference" for r in result["elements"])
            ref = None
        elif kind == "fields":
            ref = next(
                r["ref"]
                for r in result["elements"]
                if r["role"] == "textbox" and r["required"]
            )
        else:
            ref = next(
                r["ref"]
                for r in result["elements"]
                if r["role"] == "button" and r["name"] == "0"
            )
        return path, lease["view"], ref, elapsed

    sessions = []
    start = time.monotonic()
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.parallel) as pool:
        for i in range(0, args.count, 50):
            if sys.platform == "darwin" and i >= 100:
                percent = int(
                    subprocess.check_output(["memory_pressure", "-Q"], text=True)
                    .split()[-1]
                    .strip("%")
                )
                if percent < 20:
                    emit(stopped="memory pressure", percent=percent)
                    break
            sessions.extend(pool.map(open_session, range(i, min(i + 50, args.count))))
            if len(sessions) % 100 == 0:
                emit(active=len(sessions), **memory(server.pid))
        emit(
            mode=args.mode,
            opened=len(sessions),
            startup_s=round(time.monotonic() - start, 2),
            open_ms=report([s[3] for s in sessions]),
            **memory(server.pid),
        )

        def connect(session):
            import websocket

            suffix = session[1].split("#")[1]
            sid, key = suffix.split("/")
            started = time.monotonic()
            for attempt in range(2):
                try:
                    ws = websocket.create_connection(
                        "ws://" + host + "/live/" + sid,
                        origin="http://" + host,
                        subprotocols=["mar." + key],
                        timeout=5,
                    )
                    break
                except websocket.WebSocketTimeoutException:
                    if attempt or args.strict:
                        raise
            handshake_ms = (time.monotonic() - started) * 1000
            ws.settimeout(30)
            ws.send('{"op":"poll"}')
            msg = ws.recv()
            assert json.loads(msg)["patch"]
            return ws, len(msg.encode()), handshake_ms, attempt

        if args.viewers:
            import websocket

            try:
                viewers = list(pool.map(connect, sessions[: args.viewers]))
            except websocket.WebSocketTimeoutException:
                emit(error="viewer timeout", metrics=api("/metrics"))
                raise
            emit(
                handshake_ms=report([v[2] for v in viewers]),
                retries=sum(v[3] for v in viewers),
                max_ms=round(max(v[2] for v in viewers), 3),
                metrics=api("/metrics"),
            )
        else:
            viewers = []

        def action(i):
            path, _, ref, _ = sessions[i]
            cmd = (
                {"op": "act", "actions": [{"type": "click", "ref": ref}]}
                if ref
                else {"op": "find", "query": "Chapter 99"}
            )
            if args.mode == "fields":
                cmd = {
                    "op": "act",
                    "actions": [
                        {"type": "fill", "ref": ref, "text": str(round_id + 1)}
                    ],
                }
            t = time.monotonic()
            v = api(path, cmd)
            elapsed = (time.monotonic() - t) * 1000
            if ref:
                assert v["ok"] and any(
                    r["ref"] == ref
                    and r["value" if args.mode == "fields" else "name"]
                    == str(round_id + 1)
                    for r in v["changed"]
                ), str(v)[:320]
            else:
                assert v["elements"]
            size = 0
            if i < len(viewers):
                ws = viewers[i][0]
                ws.send('{"op":"poll"}')
                msg = ws.recv()
                if ref:
                    assert json.loads(msg)["patch"]
                size = len(msg.encode())
            return elapsed, size

        round_id = 0
        t0 = time.monotonic()
        sample = t0
        times = []
        sent = 0
        while True:
            for ms, size in pool.map(action, range(len(sessions))):
                times.append(ms)
                sent += size
            round_id += 1
            if time.monotonic() >= sample:
                emit(
                    elapsed=round(time.monotonic() - t0),
                    calls=len(times),
                    **memory(server.pid),
                )
                sample = time.monotonic() + 60
            if round_id >= args.rounds and time.monotonic() - t0 >= args.seconds:
                break
            if args.seconds:
                time.sleep(args.interval)
        emit(
            seconds=round(time.monotonic() - t0, 2),
            calls=len(times),
            action_ms=report(times),
            viewers=len(viewers),
            first_bytes=sum(x[1] for x in viewers),
            patch_bytes=sent,
            metrics=api("/metrics"),
            **memory(server.pid),
        )
        for ws, *_ in viewers:
            ws.close()
        list(pool.map(lambda s: api(s[0], method="DELETE"), sessions))


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary", default="target/release/mar")
    p.add_argument("--count", type=int, default=10)
    p.add_argument("--parallel", type=int, default=8)
    p.add_argument(
        "--mode", choices=["fields", "shop", "manual", "react", "mixed"], default="shop"
    )
    p.add_argument("--react-bundle", type=Path)
    p.add_argument(
        "--strict",
        action="store_true",
        help="fail on first WebSocket handshake timeout",
    )
    p.add_argument("--viewers", type=int, default=0)
    p.add_argument("--seconds", type=int, default=0)
    p.add_argument("--interval", type=float, default=1)
    p.add_argument("--rounds", type=int, default=3)
    args = p.parse_args()
    if (
        min(args.parallel, args.rounds, args.count, args.interval) <= 0
        or args.seconds < 0
    ):
        p.error(
            "positive count, rounds, interval and parallelism required, seconds must be non-negative"
        )
    if not 0 <= args.viewers <= min(args.count, 128):
        p.error("viewers must be between zero and min(count, 128)")
    if args.mode in ("react", "mixed"):
        if not args.react_bundle:
            p.error("react and mixed require --react-bundle")
        Pages.react = args.react_bundle.read_text()
    host = address()
    token = secrets.token_hex(24)
    with ThreadingHTTPServer(("127.0.0.1", 0), Pages) as site:
        threading.Thread(target=site.serve_forever, daemon=True).start()
        with subprocess.Popen(
            [
                args.binary,
                "--allow-private",
                "cloud",
                "--workers",
                str(args.count),
                "--bind",
                host,
            ],
            env={
                **{
                    k: os.environ[k]
                    for k in ("PATH", "HOME", "TMPDIR", "LANG")
                    if k in os.environ
                },
                "MAR_TOKEN": token,
            },
        ) as server:
            try:
                run(args, site, server, host, token)
            finally:
                server.terminate()
                site.shutdown()
