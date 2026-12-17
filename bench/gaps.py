"""List and group the missed URLs from a paired corpus.py run."""
import argparse
from collections import Counter
import json
from pathlib import Path


def signal(row):
    # These are observed signals. A script error can be unrelated to missing text.
    if row["failure"]:
        error = row["failure"].lower()
        if "timeout" in error or "timed out" in error:
            return "request timeout"
        if "certificate" in error or "issuer" in error:
            return "certificate error"
        if "not html" in error:
            return "non-HTML"
        return "request failed"
    if row["status"] is None:
        return "missing result"
    if row["status"] >= 400:
        return "HTTP error"
    if row["truncated"]:
        return "render limit"
    if row["errors"]:
        return "script error"
    return "no error reported"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    args = parser.parse_args()
    data = json.loads(args.results.read_text())
    if not data["chrome"] or set(data["urls"]) != set(data["chrome"]):
        parser.error("requires a Chrome reference for every URL")
    live = [r for r in data["rows"] if r["chrome_text"] >= 400]
    missed = [r for r in live if r["class"] != "reads"]
    print(f"Read {len(live)-len(missed)} of {len(live)}. Misses grouped by first signal:")
    for name, count in Counter(map(signal, missed)).most_common():
        print(f"\n{name} ({count})")
        for r in missed:
            if signal(r) == name:
                print(f"  {r['url']}  HTTP {r['status'] or '-'}  {r['text']}/{r['chrome_text']}")


if __name__ == "__main__":
    main()
