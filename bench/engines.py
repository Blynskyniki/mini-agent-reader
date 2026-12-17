"""One protocol over MAR Cloud, BrowserD and Chromium for the local benchmark."""

import contextlib
import json
import os
import secrets
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from fleet import address

ROOT = Path(__file__).resolve().parents[1]


def http(url, key, body=None):
    req = Request(
        url,
        json.dumps(body).encode() if body is not None else None,
        headers={"Authorization": "Bearer " + key, "Content-Type": "application/json"},
    )
    try:
        with urlopen(req, timeout=45) as response:
            return json.load(response)
    except HTTPError as error:
        return {"error": error.read().decode()[:250]}


def start_browserd(folder, env, host, key):
    # Local executable paths only. Keep the upstream tree unchanged.
    path = Path(os.environ["MAR_BROWSERD"]).resolve()
    source = path.read_text()
    for before, after in [
        ("/usr/bin/chromium-browser", env["MAR_CHROMIUM"]),
        ("/tmp/browser/profile", folder + "/profile"),
        ("/workspace", folder + "/files"),
    ]:
        if json.dumps(before) not in source:
            raise RuntimeError("unknown BrowserD bundle format")
        source = source.replace(json.dumps(before), json.dumps(after))
    source = source.replace('"--no-sandbox",', "").replace(
        "chromiumSandbox: false", "chromiumSandbox: true"
    )
    if "--no-sandbox" in source or "chromiumSandbox: true" not in source:
        raise RuntimeError("unsupported BrowserD bundle")
    target = Path(folder) / "browserd.cjs"
    target.write_text(source)
    env.update(BROWSERD_TOKEN=key, SERVICE_NAME="bench", PARAM_LOCALE="en-US")
    return ["node", str(target), "--port", host.split(":")[1]]


@contextlib.contextmanager
def engine(name, local=False, mar_scripts="all"):
    key = secrets.token_hex(24)
    host = address()
    base = "http://" + host
    env = {
        k: os.environ[k]
        for k in ("PATH", "HOME", "TMPDIR", "LANG", "NODE_PATH", "MAR_CHROMIUM")
        if k in os.environ
    }
    with tempfile.TemporaryDirectory() as folder:
        if name == "mar":
            cmd = (
                [os.getenv("MAR_BINARY", str(ROOT / "target/release/mar"))]
                + (["--allow-private"] if local else [])
                + ["cloud", "--workers", "1", "--bind", host, "--command-secs", "40"]
            )
            cmd.extend(
                {"all": [], "inline": ["--no-external-scripts"], "none": ["--no-js"]}[
                    mar_scripts
                ]
            )
            env["MAR_TOKEN"] = key
        elif name == "browserd":
            cmd = start_browserd(folder, env, host, key)
        elif name == "chromium":
            cmd = ["node", str(ROOT / "bench/playwright-engine.cjs")]
        else:
            raise ValueError(name)
        with subprocess.Popen(
            cmd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
        ) as proc:
            try:
                if name == "chromium":
                    ready = proc.stdout.readline()
                    if not ready:
                        raise RuntimeError("Chromium failed to start")

                    def execute(**action):
                        print(json.dumps(action), file=proc.stdin, flush=True)
                        return json.loads(proc.stdout.readline())
                else:
                    for _ in range(250):
                        if proc.poll() is not None:
                            raise RuntimeError(name + " failed to start")
                        try:
                            with urlopen(
                                Request(
                                    base + ("/metrics" if name == "mar" else "/health"),
                                    headers={"Authorization": "Bearer " + key},
                                ),
                                timeout=1,
                            ):
                                break
                        except OSError:
                            time.sleep(0.06)
                    else:
                        raise RuntimeError(name + " not ready")
                    if name == "mar":
                        endpoint = (
                            base
                            + "/sessions/"
                            + http(base + "/sessions", key, {})["session"]
                        )

                        def execute(op, **args):
                            cmd = {"op": op, **args}
                            if op in ("fill", "click"):
                                cmd = {"op": "act", "actions": [{"type": op, **args}]}
                            if op == "snapshot":
                                cmd["limit"] = 40
                            return http(endpoint, key, cmd)
                    else:

                        def execute(op, **args):
                            if op == "fill":
                                args["clear"] = True
                            return http(
                                base
                                + "/api/"
                                + {"open": "navigate", "fill": "type"}.get(op, op),
                                key,
                                args,
                            )

                yield execute, proc.pid
            finally:
                if name == "chromium":
                    proc.stdin.close()
                else:
                    proc.terminate()
                try:
                    proc.wait(timeout=6)
                except subprocess.TimeoutExpired:
                    proc.kill()
