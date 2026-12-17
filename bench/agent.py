"""Exercise the five MCP tools against a local documentation site, then soak eval."""
import argparse
from contextlib import contextmanager
import json
import statistics
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

MAR = Path(__file__).resolve().parents[1] / "target/release/mar"
PAGES = {
    "/": """<body><a href="/guide">Setup</a></body>""",
    "/guide": """<title>Setup</title><body><main><h1>Setup</h1>
        <p id="step"></p><button onclick="this.textContent='Saved'">Save</button>
        <script>setTimeout(() => document.getElementById('step').textContent =
        'Run mar mcp to start the reader.', 1000)</script></main></body>""",
}
EVAL = """(() => {
    const button = document.querySelector('button');
    button.click();
    setInterval(() => button.textContent, 1000);
    return button.textContent;
})()"""


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path not in PAGES:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.end_headers()
        self.wfile.write(PAGES[self.path].encode())

    def log_message(self, *args):
        pass


def rpc(proc, method, params):
    request = dict(jsonrpc="2.0", id=1, method=method, params=params)
    print(json.dumps(request), file=proc.stdin, flush=True)
    response = json.loads(proc.stdout.readline())
    if "error" in response or response["result"].get("isError"):
        raise RuntimeError(response)
    return response["result"]


@contextmanager
def session(binary, *flags):
    with subprocess.Popen([binary, *flags, "mcp"], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True) as proc:
        rpc(proc, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                 "clientInfo": {"name": "bench", "version": "1"}})
        print('{"jsonrpc":"2.0","method":"notifications/initialized"}', file=proc.stdin, flush=True)

        def call(name, url, **args):
            result = rpc(proc, "tools/call", {"name": name, "arguments": dict(url=url, **args)})
            return result["content"][0]["text"]

        yield proc.pid, call
    if proc.returncode:
        raise SystemExit(proc.returncode)


def check(pid, call, root, count):
    guide = json.loads(call("links", root))["links"][0]["href"]
    if guide != root + "guide" or json.loads(call("metadata", guide))["title"] != "Setup":
        raise RuntimeError("Incorrect link or title")
    for tool in ("read", "fetch_html"):
        content = call(tool, guide)
        if "Run mar mcp" not in content:
            raise RuntimeError(content)
        print(tool, len(content), "characters")

    elapsed = []
    for i in range(1, count + 1):
        start = time.perf_counter()
        if json.loads(call("evaluate", guide, expression=EVAL)) != "Saved":
            raise RuntimeError("Click was not applied")
        elapsed.append((time.perf_counter() - start) * 1000)
        if i == 10 or i % 100 == 0 or i == count:
            rss = subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)])
            print(f"{i} evaluations, RSS {int(rss)} KiB", flush=True)
    print(f"median {statistics.median(elapsed):.2f} ms")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(MAR))
    parser.add_argument("--count", type=int, default=1000)
    args = parser.parse_args()
    if args.count < 1:
        parser.error("--count must be positive")
    with HTTPServer(("127.0.0.1", 0), Handler) as http:
        threading.Thread(target=http.serve_forever, daemon=True).start()
        try:
            with session(args.binary, "--allow-private") as (pid, call):
                check(pid, call, f"http://127.0.0.1:{http.server_port}/", args.count)
        finally:
            http.shutdown()


if __name__ == "__main__":
    main()
