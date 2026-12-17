#!/usr/bin/env python3
"""Does the engine read the real web? A corpus of live sites, scored against Chrome.

Every page is reduced the same way in both engines: the settled document with
script, style, template and noscript subtrees removed, then whitespace
collapsed, then counted. A page "reads" when mar's text is at least 60% of
Chrome's on the same URL; "partial" from 10%; "empty" below that.

    python3 bench/corpus.py --chrome                 # measure Chrome too (slow)
    python3 bench/corpus.py --chrome-from corpus_results.json   # reuse a Chrome column

`bench/corpus.json` is 453 URLs: the top of the Tranco list with
infrastructure, parked, adult and duplicate hosts removed, plus the Russian web
and a set of client-rendered applications. Sites behind a bot check are kept on
purpose — they are the honest hard cases — but a host that resolved to nothing
for either engine is not a measurement of anything and was dropped.
"""
import argparse, json, re, statistics, subprocess, sys, tempfile, time
from threading import Event, Thread
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from html.parser import HTMLParser
from pathlib import Path

HERE = Path(__file__).resolve().parent
MAR = HERE.parent / "target" / "release" / "mar"
CHROME_CANDIDATES = sorted(
    Path.home().glob("Library/Caches/ms-playwright/chromium_headless_shell-*/chrome-headless-shell-mac-arm64/chrome-headless-shell")
) + sorted(Path.home().glob(".cache/ms-playwright/chromium_headless_shell-*/chrome-linux/headless_shell"))

SKIP = {"script", "style", "noscript", "template", "svg", "head"}

# A consent dialog is text a browser shows and a reader never wants: several
# kilobytes of legalese, on top of the page, from a dozen vendors. Chrome
# renders them all; the engine renders some. Counting them would reward
# rendering junk, so both engines lose them before the count.
CONSENT = re.compile(
    r"onetrust|optanon|ot-sdk|cookielaw|CybotCookiebot|qc-cmp2|didomi|sp_message|sp_veil"
    r"|usercentrics|osano|truste|trustarc|fc-consent|fc-dialog|cmpbox|cmp-container|cmp-wrapper"
    r"|iubenda|cookie-?(banner|consent|notice|bar|law|policy|modal|popup|dialog|wall)"
    r"|consent-?(banner|modal|manager|dialog|wall|popup|overlay)|gdpr|privacy-?(banner|modal|wall)",
    re.I,
)

NOT_A_DIALOG = {"html", "body", "head", "link", "meta", "script", "style", "img", "input", "br", "hr",
                "source", "base", "area", "col", "embed", "param", "track", "wbr", "iframe", "svg", "path"}

class Text(HTMLParser):
    """Visible text with script and style subtrees actually removed. A regex
    cuts at the first `</script>` inside a JS string, and mar inlines bundles
    into the document, so the error would land on one engine only. Consent
    dialogs, found by the ids and classes their vendors use, go the same way."""
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.depth = 0
        self.parts = []
        # The consent element being skipped, and how deep in same-named
        # descendants we are; end tags of void elements never come, which
        # is why this is not a stack of everything.
        self.consent_tag = None
        self.consent_level = 0
    def handle_starttag(self, tag, attrs):
        if tag in SKIP:
            self.depth += 1
        if self.consent_tag:
            if tag == self.consent_tag:
                self.consent_level += 1
            return
        # Only an element that can hold the dialog counts: a stylesheet link
        # or a script tagged with the vendor's name has no end tag to wait
        # for, and the document's own root is never the dialog.
        if tag in NOT_A_DIALOG:
            return
        for name, value in attrs:
            if name in ("id", "class") and value and CONSENT.search(value):
                self.consent_tag, self.consent_level = tag, 1
                return
    def handle_endtag(self, tag):
        if tag in SKIP and self.depth:
            self.depth -= 1
        if self.consent_tag and tag == self.consent_tag:
            self.consent_level -= 1
            if self.consent_level <= 0:
                self.consent_tag = None
    def handle_data(self, data):
        if not self.depth and not self.consent_tag:
            self.parts.append(data)

def visible_text(markup):
    p = Text()
    try:
        p.feed(markup)
    except Exception:
        pass
    return re.sub(r"\s+", " ", "".join(p.parts)).strip()

ERROR_LINE = re.compile(r"([A-Za-z]*Error|Error):\s*([^\n]{0,90})")

def signature(message):
    """Collapse one error to the shape of the bug behind it."""
    m = ERROR_LINE.search(message)
    if not m:
        return re.sub(r"https?://\S+", "<url>", message.split("\n")[0])[:80]
    kind, text = m.group(1), re.sub(r"\b\d+\b", "N", re.sub(r"https?://\S+", "<url>", m.group(2)))
    return f"{kind}: {text.strip()}"[:90]

def classify(mar_text, chrome_text, failed):
    if failed:
        return "mar refused"
    if chrome_text is None:
        return "mar has text" if mar_text >= 400 else "mar under 400"
    if chrome_text < 400 and mar_text < 400:
        return "both empty"
    if chrome_text < 400:
        return "chrome empty, mar has text"
    if mar_text < 0.1 * chrome_text:
        return "mar empty"
    if mar_text < 0.6 * chrome_text:
        return "mar partial"
    return "reads"

ORDER = ["reads", "mar partial", "mar empty", "mar refused", "both empty", "chrome empty, mar has text",
         "mar has text", "mar under 400"]

def chrome_one(chrome, url, budget_ms):
    started = time.perf_counter()
    try:
        r = subprocess.run(
            [str(chrome), "--headless", "--disable-gpu", "--no-sandbox", "--hide-scrollbars",
             "--disable-dev-shm-usage", f"--virtual-time-budget={budget_ms}",
             f"--timeout={budget_ms + 12000}", "--dump-dom", url],
            capture_output=True, timeout=(budget_ms + 25000) / 1000)
        ok, out = r.returncode == 0, r.stdout
    except subprocess.TimeoutExpired as e:
        ok, out = False, e.stdout or b""
    ms = round((time.perf_counter() - started) * 1000)
    return {"text": len(visible_text(out.decode("utf-8", "replace"))) if ok else 0, "ms": ms, "ok": ok}

def stop_stalled_process(proc, progress, seconds):
    while progress.wait(seconds):
        progress.clear()
        if proc.poll() is not None:
            return
    if proc.poll() is None:
        print(f"  no mar records for {seconds}s, stopping the stalled batch", flush=True)
        proc.kill()


def collect_records(stream, records, progress, total, started):
    for raw in stream:
        raw = raw.strip()
        if not raw:
            continue
        try:
            obj = json.loads(raw)
        except json.JSONDecodeError:
            continue
        if "url" not in obj:
            continue
        if "html" in obj:
            obj["text"] = len(visible_text(obj.pop("html")))
        records[obj["url"]] = obj
        progress.set()
        if len(records) % 50 == 0:
            print(f"  {len(records)}/{total} {time.perf_counter()-started:.0f}s", flush=True)


def mar_pass(binary, urls, timeout_ms, concurrency, extra):
    """One `mar scrape --shape html` over the corpus, streamed: a corpus of
    settled documents with bundles inlined runs to hundreds of megabytes."""
    cmd = [str(binary), "scrape", "-q", "--shape", "html", "--timeout-ms", str(timeout_ms),
           "-c", str(concurrency), *extra, "-"]
    started = time.perf_counter()
    records = {}
    progress = Event()
    # Do not let a full stderr pipe block a worker while we read stdout.
    with tempfile.TemporaryFile() as log, subprocess.Popen(
        cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log
    ) as proc:
        watchdog = Thread(target=stop_stalled_process,
                          args=(proc, progress, max(60, 4 * timeout_ms / 1000)), daemon=True)
        watchdog.start()
        try:
            with proc.stdin:
                proc.stdin.write("\n".join(urls).encode())
            collect_records(proc.stdout, records, progress, len(urls), started)
            rc = proc.wait()
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            progress.set()
            watchdog.join()
        log.seek(0)
        err = log.read().decode("utf-8", "replace")
    print(f"  [mar] {len(records)}/{len(urls)} in {time.perf_counter()-started:.0f}s, exit {rc}", flush=True)
    if "panicked" in err:
        print("  " + err[err.find("panicked"):][:400], flush=True)
    missing = set(urls) - records.keys()
    if rc or missing:
        sys.exit(f"incomplete mar run: exit {rc}, {len(missing)} missing URLs")
    return records

def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--corpus", default=str(HERE / "corpus.json"))
    ap.add_argument("--binary", default=str(MAR))
    ap.add_argument("--chrome", action="store_true", help="measure Chrome on every URL first")
    ap.add_argument("--chrome-from", default=None, help="reuse the Chrome column of an earlier results file")
    ap.add_argument("--chrome-binary", default=str(CHROME_CANDIDATES[-1]) if CHROME_CANDIDATES else None)
    ap.add_argument("--chrome-workers", type=int, default=2)
    ap.add_argument("--chrome-budget", type=int, default=8000)
    ap.add_argument("--timeout-ms", type=int, default=15000)
    ap.add_argument("--concurrency", type=int, default=6)
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--out", default=str(HERE / "corpus_results.json"))
    ap.add_argument("extra", nargs="*", help="passed to `mar scrape`, e.g. --no-impersonate")
    args = ap.parse_args()

    urls = json.loads(Path(args.corpus).read_text())
    if args.limit:
        urls = urls[: args.limit]

    chrome = {}
    if args.chrome_from:
        chrome = json.loads(Path(args.chrome_from).read_text())["chrome"]
        if not set(urls).issubset(chrome):
            ap.error("--chrome-from is missing reference URLs")
        chrome = {url: chrome[url] for url in urls}
        print(f"  [chrome] {len(chrome)} reused from {args.chrome_from}", flush=True)
    elif args.chrome:
        if not args.chrome_binary:
            sys.exit("no chrome-headless-shell found; install one with `npx playwright install chromium`")
        started = time.perf_counter()
        with ThreadPoolExecutor(max_workers=args.chrome_workers) as ex:
            for url, res in zip(urls, ex.map(lambda u: chrome_one(args.chrome_binary, u, args.chrome_budget), urls)):
                chrome[url] = res
                if len(chrome) % 50 == 0:
                    print(f"  [chrome] {len(chrome)}/{len(urls)}", flush=True)
        # The headless shell hangs on a few sites in every batch, more of them
        # the more of it run at once, and a hung Chrome is not a measurement
        # of the site. Those get a second, unhurried try one at a time.
        hung = [u for u in urls if not chrome[u]["ok"]]
        print(f"  [chrome] retrying {len(hung)} URLs", flush=True)
        for url in hung:
            again = chrome_one(args.chrome_binary, url, args.chrome_budget)
            if again["text"] > chrome[url]["text"]:
                chrome[url] = again
        print(f"  [chrome] read {sum(1 for r in chrome.values() if r['text'] >= 400)}/{len(urls)} "
              f"in {time.perf_counter()-started:.0f}s; {len(hung)} retried alone", flush=True)
    else:
        print("  no Chrome column: reporting absolute mar text counts only", flush=True)

    if args.chrome and not args.chrome_from:
        # Keep a reusable reference even if the subsequent batch fails.
        reference = Path(args.out).with_suffix(".chrome.json")
        reference.write_text(json.dumps({"chrome": chrome}, ensure_ascii=False))
        print(f"  [chrome] saved reference to {reference}", flush=True)

    records = mar_pass(args.binary, urls, args.timeout_ms, args.concurrency, args.extra)
    rows = []
    for url in urls:
        r = records.get(url) or {}
        report = r.get("report") or {}
        ref = chrome.get(url) or {"text": 0, "ms": 0}
        failed = bool(r.get("error")) and not report
        rows.append({
            "url": url, "status": report.get("status"), "text": r.get("text", 0),
            "chrome_text": ref["text"], "chrome_ms": ref["ms"],
            "ms": report.get("total_ms"), "scripts_run": report.get("scripts_run"),
            "requests": report.get("subresource_requests"), "truncated": report.get("truncated"),
            "final_url": report.get("final_url"), "errors": report.get("errors") or [],
            "failure": r.get("error"), "class": classify(r.get("text", 0), ref["text"] if chrome else None, failed),
        })
    Path(args.out).write_text(json.dumps({"urls": urls, "chrome": chrome, "rows": rows}, ensure_ascii=False, indent=0))

    total = len(rows)
    classes = Counter(r["class"] for r in rows)
    print(f"\n=== {args.out} ===")
    for k in ORDER:
        if classes[k]:
            print(f"  {classes[k]:>4}  {classes[k]/total*100:5.1f}%  {k}")
    live = [r for r in rows if r["chrome_text"] >= 400]
    if live:
        print(f"  Chrome read {len(live)}; of those mar reads {sum(1 for r in live if r['class'] == 'reads')}")
    errs, examples = Counter(), defaultdict(list)
    for r in rows:
        for s in {signature(e) for e in r["errors"]}:
            errs[s] += 1
            examples[s].append(r["url"])
    print(f"  pages with script errors: {sum(1 for r in rows if r['errors'])}")
    for s, n in errs.most_common(15):
        print(f"    {n:>4}  {s}    e.g. {examples[s][0]}")
    fails = Counter((r["failure"] or "")[:60] for r in rows if r["class"] == "mar refused")
    if fails:
        print("  refused:")
        for s, n in fails.most_common(8):
            print(f"    {n:>4}  {s}")
    ok = sorted(r["ms"] for r in rows if r["status"] == 200 and r["ms"])
    if ok:
        print(f"  median ms {statistics.median(ok):.0f}  p90 {ok[int(len(ok)*0.9)]}")

if __name__ == "__main__":
    main()
