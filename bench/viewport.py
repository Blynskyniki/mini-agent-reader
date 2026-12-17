"""Verify virtual window paging and the authorized viewer feedback channel."""

import argparse
import json
import os
import secrets
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import websocket
from engines import http
from fleet import address


class LongPage(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.end_headers()
        self.wfile.write(
            (
                '<body><input placeholder="Change"><button>Start</button><button>Finish</button><main>'
                + "<p>Chapter</p>" * 6000
                + "<p>Last paragraph</p></main></body>"
            ).encode()
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default="target/release/mar")
    parser.add_argument("--demo", action="store_true")
    args = parser.parse_args()
    host = address()
    token = secrets.token_hex(24)
    base = "http://" + host
    with (
        ThreadingHTTPServer(("127.0.0.1", 0), LongPage) as site,
        subprocess.Popen(
            [args.binary, "--allow-private", "cloud", "--workers", "1", "--bind", host],
            env=dict(os.environ, MAR_TOKEN=token),
        ) as server,
    ):
        threading.Thread(target=site.serve_forever, daemon=True).start()
        try:
            for _ in range(100):
                try:
                    lease = http(base + "/sessions", token, {})
                    break
                except OSError:
                    time.sleep(0.05)
            endpoint = base + "/sessions/" + lease["session"]
            result = http(
                endpoint,
                token,
                {"op": "open", "url": f"http://127.0.0.1:{site.server_port}/"},
            )
            ref = next(r["ref"] for r in result["elements"] if r["name"] == "Finish")
            if args.demo:
                print(base + lease["control"], flush=True)
                for line in iter(input, "quit"):
                    print(
                        str(http(endpoint, token, json.loads(line)))[:350], flush=True
                    )
                return

            def connect(role):
                sid, key = lease[role].split("#")[1].split("/")
                return websocket.create_connection(
                    "ws://" + host + "/live/" + sid,
                    origin=base,
                    subprotocols=["mar." + key],
                    timeout=30,
                )

            for role in ["view", "control"]:
                ws = connect(role)

                def command(ws=ws, **msg):
                    ws.send(json.dumps(msg))
                    return json.loads(ws.recv())

                first = command(op="poll")
                total = first["meta"]["windows"]
                seq = first["meta"]["sequence"]
                assert total == 3 and "Last paragraph" not in str(first["patch"])
                command(op="poll", sequence=seq, visible=[ref, "foreign"])
                snapshot = http(endpoint, token, {"op": "snapshot", "viewport": True})
                if role == "view":
                    assert snapshot["viewport_source"] == "estimated"
                else:
                    assert snapshot["viewport_source"] == "viewer"
                    assert [r["ref"] for r in snapshot["elements"]] == [ref]
                    observer = connect("view")
                    try:
                        command(observer, op="poll")
                        command(observer, op="window", sequence=seq, window=1)
                        assert (
                            http(endpoint, token, {"op": "snapshot", "viewport": True})[
                                "viewport_source"
                            ]
                            == "viewer"
                        )
                    finally:
                        observer.close()
                last = command(op="window", sequence=seq, window=total - 1)
                assert "Last paragraph" in str(last["patch"]) and last["removed"]
                assert "error" in command(op="window", window=0, sequence=seq - 1)
                if role == "control":
                    command(op="take")
                    assert "error" in http(endpoint, token, {"op": "snapshot"})
                    command(op="release")
                    field = next(
                        r["ref"] for r in result["elements"] if r["role"] == "textbox"
                    )
                    fill = {
                        "op": "act",
                        "actions": [
                            {"type": "fill", "ref": field, "text": "Change value"}
                        ],
                    }
                    assert "CONTROL_RETURNED" in http(endpoint, token, fill)["error"]
                    assert http(endpoint, token, {"op": "snapshot"})["control_returned"]
                    command(op="window", sequence=seq, window=0)
                    assert "_field" not in http(endpoint, token, fill)
                    patch = command(op="poll")
                    assert (
                        len(patch["patch"]) == 1
                        and next(iter(patch["patch"].values()))["value"]
                        == "Change value"
                    )
                ws.close()
                print(
                    role,
                    "parts",
                    total,
                    "first nodes",
                    len(first["patch"]),
                    "released",
                    len(last["removed"]),
                    "added",
                    len(last["patch"]),
                )
        finally:
            server.terminate()
            site.shutdown()


if __name__ == "__main__":
    main()
