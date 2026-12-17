"""Cloud API integration test. --demo keeps the local viewer open for inspection."""

import argparse
import concurrent.futures
import json
import os
import secrets
import socket
import subprocess
import threading
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from session import Site, ThreadingHTTPServer


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--demo", action="store_true")
    parser.add_argument("--binary", default="target/debug/mar")
    parser.add_argument("--count", type=int, default=3)
    args = parser.parse_args()
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        bind = "127.0.0.1:" + str(sock.getsockname()[1])
    root = "http://" + bind
    token = secrets.token_hex(24)

    def api(path, cmd=None, method=None, auth=token, origin=None):
        data = json.dumps(cmd).encode() if cmd is not None else None
        req = Request(
            root + path,
            data,
            headers={"Authorization": "Bearer " + auth},
            method=method,
        )
        if origin is not None:
            req.add_header("Origin", origin)
        with urlopen(req, timeout=12) as res:
            if res.status == 202:
                assert not res.read()
                return res.status
            return (
                res.read()
                if res.headers.get_content_type() == "image/png"
                else json.load(res)
            )

    def expect(code, *a, **kw):
        try:
            api(*a, **kw)
        except HTTPError as e:
            assert e.code == code, e
            return
        raise AssertionError("unexpected success")

    with ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
        threading.Thread(target=site.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{site.server_port}/"
        launch = [
            args.binary,
            "--allow-private",
            "cloud",
            "--bind",
            bind,
            "--workers",
            str(args.count),
            "--command-secs",
            "4",
        ]
        with subprocess.Popen(launch, env=dict(os.environ, MAR_TOKEN=token)) as server:
            try:
                for _ in range(80):
                    try:
                        api("/metrics")
                        break
                    except OSError:
                        time.sleep(0.05)
                expect(401, "/metrics", auth="invalid")
                leases = [api("/sessions", {}) for _ in range(args.count)]
                expect(503, "/sessions", {})
                paths = ["/sessions/" + lease["session"] for lease in leases]
                start = time.monotonic()
                with concurrent.futures.ThreadPoolExecutor(max_workers=16) as pool:
                    snaps = list(
                        pool.map(lambda p: api(p, {"op": "open", "url": url}), paths)
                    )
                print(
                    "open",
                    args.count,
                    "ms",
                    round(1000 * (time.monotonic() - start)),
                    flush=True,
                )
                if os.name == "posix":
                    stats = subprocess.check_output(
                        ["ps", "-Ao", "ppid,rss"], text=True
                    )
                    rss = [
                        int(line.split()[1])
                        for line in stats.splitlines()
                        if line.split()[0] == str(server.pid)
                    ]
                    if rss:
                        print(
                            "workers",
                            len(rss),
                            "mean RSS KiB",
                            round(sum(rss) / len(rss)),
                            "max",
                            max(rss),
                        )
                snap = snaps[0]
                ref = next(r["ref"] for r in snap["elements"] if r["role"] == "button")
                frame = api(paths[0], {"op": "frame"})
                assert "private-value" not in str(frame)
                assert any(
                    n["text"] == "Save" and n["w"] > 0 for n in frame["nodes"]
                ), frame
                png = api(paths[0], {"op": "screenshot"})
                assert png[:4] == b"\x89PNG"
                print("frame", len(frame["nodes"]), "PNG", len(png), flush=True)
                if args.demo:
                    print(root + leases[0]["control"], flush=True)
                    print(root + leases[0]["view"], flush=True)
                    print("ready", flush=True)
                    for line in iter(input, "quit"):
                        try:
                            print(api(paths[0], json.loads(line)), flush=True)
                        except HTTPError as e:
                            print(e.code, e.read(), flush=True)
                    return
                act = {"op": "act", "actions": [{"type": "click", "ref": ref}]}
                changed = api(paths[0], act)
                assert changed["changed"][0]["name"] == "Saved"
                durations = []
                for i in range(100):
                    now = time.monotonic()
                    result = api(
                        paths[0],
                        {
                            "op": "act",
                            "actions": [
                                {
                                    "type": "fill",
                                    "ref": next(
                                        r["ref"]
                                        for r in snap["elements"]
                                        if r["role"] == "textbox"
                                    ),
                                    "text": str(i),
                                }
                            ],
                        },
                    )
                    durations.append(1000 * (time.monotonic() - now))
                    assert result["changed"][0]["value"] == str(i)
                print(
                    "100 fills p50/p95 ms",
                    round(sorted(durations)[49], 2),
                    round(sorted(durations)[94], 2),
                    "snapshot and delta bytes",
                    *[
                        len(
                            json.dumps(
                                v, ensure_ascii=False, separators=(",", ":")
                            ).encode()
                        )
                        for v in (snap, changed)
                    ],
                )
                if args.count > 1:
                    assert not api(paths[1], {"op": "find", "query": "Saved"})[
                        "elements"
                    ]
                expect(401, paths[0], {"op": "frame"}, auth=leases[0]["agent_key"])
                if args.count > 1:
                    expect(
                        401, paths[1], {"op": "snapshot"}, auth=leases[0]["agent_key"]
                    )
                from agent import rpc

                env = dict(
                    os.environ,
                    MAR_SESSION_KEY=leases[0]["agent_key"],
                    MAR_SESSION_URL=root + paths[0],
                )
                with subprocess.Popen(
                    [args.binary, "mcp"],
                    env=env,
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    text=True,
                ) as mcp:
                    assert [t["name"] for t in rpc(mcp, "tools/list", {})["tools"]] == [
                        "browser"
                    ]
                    found = rpc(
                        mcp,
                        "tools/call",
                        {
                            "name": "browser",
                            "arguments": {"op": "find", "query": "Saved"},
                        },
                    )
                    assert "Saved" in str(found)
                key = leases[0]["agent_key"]
                endpoint = paths[0] + "/mcp"

                def rpc_http(method, params=None):
                    msg = {
                        "jsonrpc": "2.0",
                        "id": 13,
                        "method": method,
                        "params": params or {},
                    }
                    return api(endpoint, msg, auth=key)

                expect(
                    401,
                    endpoint,
                    {"jsonrpc": "2.0", "method": "tools/list", "id": 3},
                    auth=token,
                )
                expect(405, endpoint, auth=key)
                expect(
                    403,
                    endpoint,
                    {"jsonrpc": "2.0", "method": "ping", "id": 4},
                    auth=key,
                    origin="https://example.org",
                )
                if args.count > 1:
                    expect(
                        401,
                        endpoint,
                        {"jsonrpc": "2.0", "method": "ping", "id": 5},
                        auth=leases[1]["agent_key"],
                    )
                assert (
                    rpc_http("initialize")["result"]["serverInfo"]["name"]
                    == "mini-agent-reader"
                )
                assert (
                    api(
                        endpoint,
                        {"jsonrpc": "2.0", "method": "notifications/initialized"},
                        auth=key,
                    )
                    == 202
                )
                assert [
                    v["name"] for v in rpc_http("tools/list")["result"]["tools"]
                ] == ["browser"]
                assert "Saved" in str(
                    rpc_http(
                        "tools/call",
                        {
                            "name": "browser",
                            "arguments": {"op": "find", "query": "Saved"},
                        },
                    )
                )
                assert "error" in rpc_http(
                    "tools/call", {"name": "read", "arguments": {"url": url}}
                )
                assert rpc_http(
                    "tools/call", {"name": "browser", "arguments": {"op": "frame"}}
                )["result"]["isError"]
                geometry = api(paths[0], {"op": "open", "url": url + "geometry"})
                assert "1/true/true" in str(geometry), geometry
                boxes = {n["text"]: n for n in api(paths[0], {"op": "frame"})["nodes"]}
                assert boxes["R"]["x"] - boxes["L"]["x"] == 92, boxes
                assert boxes["B"]["x"] - boxes["A"]["x"] == 90, boxes
                api(paths[0], {"op": "suspend"})
                restored = api(paths[0], {"op": "restore"})
                assert "2/true/true" in str(restored), restored
                # Read-only belongs to the tab, including through suspend/restore.
                open_args = {
                    "op": "open",
                    "url": url + "reading",
                    "no_js": True,
                    "new_tab": True,
                    "compact": True,
                }
                raw = rpc_http(
                    "tools/call", {"name": "browser", "arguments": open_args}
                )
                reading = json.loads(raw["result"]["content"][0]["text"])
                assert reading["read_only"] and reading["elements"][0][2] == "Source", (
                    reading
                )
                blocked = {
                    "op": "act",
                    "actions": [{"type": "click", "ref": reading["elements"][0][0]}],
                }
                expect(422, paths[0], blocked)
                previous = api(paths[0], {"op": "switch", "tab": geometry["tab"]})
                assert not previous.get("read_only")
                api(paths[0], {"op": "switch", "tab": reading["tab"]})
                api(paths[0], {"op": "suspend"})
                resumed = api(paths[0], {"op": "restore"})
                assert (
                    resumed["read_only"] and resumed["elements"][0]["name"] == "Source"
                )
                active = api(paths[0], {"op": "open", "url": url + "reading"})
                assert (
                    not active.get("read_only")
                    and active["elements"][0]["name"] == "Interactive"
                )
                assert active["elements"][0]["ref"] != reading["elements"][0][0]
                assert (
                    "STALE_REF"
                    in rpc_http(
                        "tools/call", {"name": "browser", "arguments": blocked}
                    )["result"]["content"][0]["text"]
                )
                api(paths[0], {"op": "pause"})
                expect(409, paths[0], act)
                api(paths[0], {"op": "resume"})
                site.submitted = 0
                form = api(paths[0], {"op": "open", "url": url + "form"})
                submit = next(
                    r["ref"] for r in form["elements"] if r["role"] == "button"
                )
                expect(
                    409,
                    paths[0],
                    {"op": "act", "actions": [{"type": "click", "ref": submit}]},
                )
                assert site.submitted == 1
                assert api(paths[0], {"op": "tabs"})["tabs"] == []
                assert api("/metrics")["restarts"] == 1
                api(paths[0], {"op": "open", "url": url})
                expect(422, paths[0], act)
                if args.count > 1:
                    assert api(paths[1], {"op": "snapshot"})["title"] == "Shop"
                for p in paths:
                    try:
                        api(p, method="DELETE")
                    except HTTPError as e:
                        assert e.code == 404
                assert api("/metrics")["active"] == 0
                assert site.submitted == 1
            finally:
                server.terminate()
                site.shutdown()


if __name__ == "__main__":
    main()
