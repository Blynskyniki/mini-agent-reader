"""Measure MCP payloads for three public documentation lookups (requires tiktoken)."""
import json
import time

import tiktoken

from agent import MAR, session

# Follow a real navigation link, then check a fact in the destination.
TASKS = [
    ("https://doc.rust-lang.org/book/", "ch04-01-what-is-ownership.html", "scope"),
    ("https://docs.python.org/3/", "tutorial/index.html", "interpreter"),
    ("https://react.dev/", "/learn", "useState"),
]


def lookup(call, codec, root, suffix, marker):
    links = json.loads(call("links", root, limit=500))["links"]
    target = next((link["href"] for link in links if link["href"].endswith(suffix)), None)
    if not target:
        raise RuntimeError(f"No link ending in {suffix} on {root}")
    print(target)
    for name in ("read", "fetch_html"):
        start = time.perf_counter()
        text = call(name, target)
        ms = round((time.perf_counter() - start) * 1000)
        if marker.lower() not in text.lower():
            raise RuntimeError(f"{name} missing {marker}")
        print(name, len(codec.encode_ordinary(text)), "tokens", ms, "ms")


if __name__ == "__main__":
    codec = tiktoken.get_encoding("o200k_base")
    failures = 0
    with session(MAR) as (_, call):
        for task in TASKS:
            try:
                lookup(call, codec, *task)
            except RuntimeError as error:
                failures += 1
                print(error)
    raise SystemExit(bool(failures))
