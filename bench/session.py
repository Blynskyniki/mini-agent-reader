"""Loopback-only integration and latency checks for MAR."""

import argparse
import json
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


class Site(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        self.server.submitted += 1
        time.sleep(6)

    def do_GET(self):
        self.send_response(200)
        self.send_header(
            "Content-Type",
            "text/javascript"
            if self.path.endswith(".js")
            else "text/css"
            if self.path.endswith(".css")
            else "text/html; charset=utf-8",
        )
        self.end_headers()
        if self.path == "/outline":
            self.wfile.write(b"""<body>
            <h1><span>R</span><span>u</span><span>n</span></h1>
            <button aria-controls="menu" aria-expanded="false">Options</button>
            <div id="menu"><a href="/unused">Hidden link</a></div>
            <button id="open" onclick="document.querySelector('section').hidden=false">Settings</button>
            <section hidden role="dialog" aria-modal="true">
              <h2>Preferences</h2>
              <form><label for="email">Business email</label><input id="email" placeholder="Work" type="email" required>
              <input type="password" value="private-value">
              <button type="button" onclick="document.querySelector('section').hidden=true">Dismiss</button></form>
            </section>
            <p>Current <button onclick="this.textContent='After'">Before</button></p>
            <p style="display:none">Private note</p>
            <div style="height:1500px"></div><button>Below fold</button>
            </body>""")
        elif self.path == "/form":
            self.wfile.write(
                b'<body><form method="post" action="/stall"><button>Confirm</button></form></body>'
            )
        elif self.path == "/catalog":
            cards = "".join(
                f"""<article><h2>Notebook {i}</h2><button onclick="this.textContent='In cart'">Add {i}</button></article>"""
                for i in range(100)
            )
            self.wfile.write(f"<main>{cards}</main>".encode())
        elif self.path == "/style.css":
            self.wfile.write(
                b".row {display:flex;gap:12px} .item {width:80px;height:40px} .grid{display:grid;grid-template-columns: 90px 1fr;}"
            )
        elif self.path == "/geometry":
            self.wfile.write(b"""<link rel="stylesheet" href="/style.css"><body>
              <div class=row><button class=item>L</button><button class=item>R</button></div>
              <div class=grid><button>A</button><button>B</button></div>
              <h2 id=test>Wait</h2><script>
                const item=document.querySelector('.item'), output=document.querySelector('h2');
                const count=Number(sessionStorage.getItem('counter')||0)+1;
                sessionStorage.setItem('counter',String(count));
                let resized=false, visible=false;
                function update(){ output.textContent=[count,resized,visible].join('/'); }
                new ResizeObserver(([e])=>{resized=e.contentRect.width===80;update()}).observe(item);
                new IntersectionObserver(([e])=>{visible=e.isIntersecting;update()}).observe(item);
              </script></body>""")
        elif self.path == "/reading":
            self.wfile.write(b"""<body><button>Source</button>
              <script>document.querySelector('button').textContent='Interactive'</script></body>""")
        elif self.path == "/partial":
            self.wfile.write(
                b'<button onclick="this.textContent=42">Change</button><script defer src="/late.js"></script>'
            )
        elif self.path == "/late.js":
            time.sleep(2)
        elif self.path == "/queue":
            self.server.tenth = threading.Event()
            page = "<h1></h1>" + "".join(
                f'<script defer src="/part-{i}.js"></script>' for i in range(1, 11)
            )
            self.wfile.write(page.encode())
        elif self.path.startswith("/part-"):
            part = self.path[6:-3]
            if part == "9" and not self.server.tenth.wait(3):
                part = "blocked"
            if part == "10":
                self.server.tenth.set()
            self.wfile.write(
                f'document.querySelector("h1").textContent+="{part}";'.encode()
            )
        elif self.path == "/slow":
            self.wfile.write(
                b'<body><main><h1>EARLY</h1><p>First paragraph of the article. More facts and details for the reader.</p><script src="/a.js"></script><script defer src="/d.js"></script>'
            )
            self.wfile.flush()
            time.sleep(0.65)
            self.server.tail_time = time.monotonic()
            self.wfile.write(b'<p id="tail">Final paragraph.</p></main></body>')
        elif self.path == "/a.js":
            self.server.script_time = time.monotonic()
            self.wfile.write(
                b'document.querySelector("h1").textContent=document.getElementById("tail")?"WRONG":"BLOCKING"'
            )
        elif self.path == "/d.js":
            self.wfile.write(b'document.getElementById("tail").textContent="DEFERRED"')
        else:
            self.wfile.write(b"""<title>Shop</title><body><main><h1>Stationery</h1>
              <input placeholder="Search"><input type=password value="private-value">
              <button onclick="setTimeout(()=>this.textContent='Saved',50)">Save</button>
              <select><option value="A">Alpha</option><option value="B">Beta</option></select>
              <a href="/next">Next</a><p>Details</p></main></body>""")


def check_stream(binary, url, site):
    start = time.monotonic()
    with subprocess.Popen(
        [binary, "--allow-private", "stream", url + "slow"],
        stdout=subprocess.PIPE,
        text=True,
    ) as proc:
        events = [(json.loads(line), time.monotonic() - start) for line in proc.stdout]
        assert proc.wait() == 0
    print(events, "script", site.script_time - start)
    assert site.script_time < site.tail_time
    assert any(
        e["event"] == "preview" and start + t < site.tail_time for e, t in events
    )
    final = events[-1][0]["markdown"]
    assert "BLOCKING" in final and "DEFERRED" in final


def check_partial(binary, url):
    from unittest.mock import patch

    from agent import session

    with (
        patch.dict("os.environ", MAR_TIMEOUT_MS="800"),
        session(binary, "--allow-private") as (_, call),
    ):
        opened = json.loads(call("browser", url + "partial", op="open"))
        assert opened["truncated"], opened
        ref = opened["elements"][0]["ref"]
        delta = json.loads(
            call("browser", None, op="act", actions=[{"type": "click", "ref": ref}])
        )
        assert delta["changed"][0]["name"] == "42" and delta["truncated"], delta
        assert json.loads(call("browser", None, op="snapshot", compact=True))[
            "truncated"
        ]


def check_actions(binary, url):
    from agent import session

    with session(binary, "--allow-private") as (_, call):

        def run(op, **args):
            result = json.loads(call("browser", args.pop("url", None), op=op, **args))
            print(op, len(json.dumps(result)))
            assert "private-value" not in str(result)
            return result

        snap = run("open", url=url)
        refs = {row["role"]: row["ref"] for row in snap["elements"]}
        start = time.monotonic()
        update = run(
            "act",
            revision=snap["revision"],
            actions=[
                {"type": "fill", "ref": refs["textbox"], "text": "pen"},
                {"type": "select", "ref": refs["combobox"], "value": "B"},
                {"type": "click", "ref": refs["button"]},
                {"type": "wait", "text": "Saved"},
            ],
        )
        print("batch ms", round(1000 * (time.monotonic() - start), 1))
        assert update["ok"] and len(update["changed"]) == 3
        assert run("find", query="Saved")["elements"][0]["ref"] == refs["button"]
        second = run("open", url=url, new_tab=True)
        assert not run("act", actions=[{"type": "click", "ref": refs["button"]}])["ok"]
        run("close", tab=second["tab"])
        assert "Details" in run("extract")["text"]
        assert run("find", query="Saved")["elements"][0]["ref"] == refs["button"]
        assert (
            run("act", actions=[{"type": "click", "ref": refs["link"]}])["url"]
            == url + "next"
        )
        queued = run("open", url=url + "queue")
        assert queued["elements"][0]["name"] == "12345678910", queued
        outline = run("open", url=url + "outline", full=True)
        names = [row["name"] for row in outline["elements"]]
        assert "Run" in names and not {
            "R",
            "u",
            "n",
            "Private note",
            "Hidden link",
            "Business email",
        }.intersection(names), names
        viewport = run("snapshot", viewport=True)
        assert viewport["viewport_source"] == "estimated" and "Below fold" not in str(
            viewport
        )
        before = next(row for row in outline["elements"] if row["name"] == "Before")
        small = run("find", query="Before", compact=True)
        assert [before["ref"], "button", "Before"] in small["elements"]
        update = run(
            "act", actions=[{"type": "click", "ref": before["ref"]}], compact=True
        )
        assert sorted(row[2] for row in update["changed"]) == [
            "After",
            "Current After",
        ], update
        settings = next(
            r["ref"] for r in outline["elements"] if r["name"] == "Settings"
        )
        run("act", actions=[{"type": "click", "ref": settings}])
        modal = run("snapshot")
        assert "Below fold" not in str(modal) and "Settings" not in str(modal)
        email = next(r for r in modal["elements"] if r["role"] == "textbox")
        assert (
            email["name"] == "Business email"
            and email["required"]
            and email["placeholder"] == "Work"
        ), email
        assert (
            run(
                "act",
                actions=[
                    {"type": "fill", "ref": email["ref"], "text": "test@example.com"}
                ],
            )["changed"][0]["value"]
            == "test@example.com"
        )
        first = run("open", url=url + "catalog")
        assert len(first["elements"]) == 16 and first["next"] == 16
        second = run("snapshot", offset=16)
        assert not {r["ref"] for r in first["elements"]} & {
            r["ref"] for r in second["elements"]
        }
        target = run("find", query="Add 99")["elements"][0]["ref"]
        start = time.monotonic()
        result = run("act", actions=[{"type": "click", "ref": target}])
        print("100 cards delta ms", round(1000 * (time.monotonic() - start), 1))
        assert len(result["changed"]) == 1 and result["changed"][0]["name"] == "In cart"
        assert not result["resync"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default="target/debug/mar")
    binary = Path(parser.parse_args().binary).resolve()
    with ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
        threading.Thread(target=site.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{site.server_port}/"
        check_stream(binary, url, site)
        check_actions(binary, url)
        check_partial(binary, url)
        site.shutdown()
