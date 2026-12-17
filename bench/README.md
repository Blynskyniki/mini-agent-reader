# Benchmarks

Numbers in the project README come from these harnesses.

## `run.py` — head to head against Chromium

Serves identical local pages to `mar` and to `chrome-headless-shell`, asks both
for the same thing (the DOM after scripts have run), and measures each the same
way: a fresh process per page, wall time from spawn to exit, peak resident
memory read from the kernel through `/usr/bin/time`.

Local pages, so the figures describe the engines and not the network. Median of
several runs, first discarded, because a first run pays for page cache.

```bash
python3 bench/fixtures.py 8760 &
BENCH_RUNS=7 python3 bench/run.py
```

It also checks that both engines produced the same page. Each case has a marker
that appears only once the scripts have run — text arriving from `fetch`, or a
chunk appended three seconds in. If one engine misses its marker, the timings
are comparing different amounts of work and the comparison is void.

Chromium comes from a Playwright install (`npx playwright install chromium`).
Without one the harness skips the comparison and reports `mar` alone.

## `real.py` — real sites

Wall time here includes the network and says more about the site than the
engine. Memory does not: it follows document size and how much script the page
runs, which is what these numbers are for.

```bash
python3 bench/real.py
```

## `corpus.py` — does it read the real web?

`corpus.json` is 453 live URLs: the top of the Tranco list with
infrastructure, parked, adult and duplicate hosts removed, plus the Russian
web and a set of client-rendered applications. Sites behind a bot check are
kept on purpose; hosts that resolve to nothing were dropped, because they
measure the network and not the engine.

Every page is reduced the same way in both engines — the settled document
with script, style, template and noscript subtrees removed, consent dialogs
removed by the ids and classes their vendors use, whitespace collapsed — and
mar's text is compared with Chrome's on the same URL in the same session. A
page "reads" at 60% of Chrome's text or more. Chrome is driven two at a time:
the headless shell hangs on a few sites in every batch, more of them the more
of it runs at once, and a hung run is retried alone before it counts as empty.

```bash
python3 bench/corpus.py --chrome                          # Chrome too, ~7 min
python3 bench/corpus.py --chrome-from bench/corpus_results.json   # reuse it
python3 bench/corpus.py --chrome-from ... -- --no-impersonate     # rustls handshake
```

Run the whole corpus at `--concurrency 6`, which is what Chrome gets. A page
that reads on its own and not in the batch is usually the batch: one proxy,
six pages of subresources at once, and a budget of fifteen seconds.

## Reading the results

`chrome-headless-shell` is Chromium's lightest path: no interface, no GPU
process. Comparing against it rather than against full Chromium through
Puppeteer is the harder comparison to win, and the honest one to publish.

The deferred-work case runs Chromium with `--virtual-time-budget`, its own
mechanism for collapsing timer delays. Without that flag the gap on that row
would be roughly 400×, which would say more about the flag than about either
engine.

## MCP workloads

Build with `cargo build --release --features mar-cli/browser-tls` first.

* `python3 bench/agent.py --count 5000` serves a local documentation site,
  follows a link, checks metadata and delayed content, and repeatedly clicks a
  button in a new page in the same MCP server. Each evaluation leaves an
  interval pending. The script samples the server's RSS via `ps` on macOS or
  Linux. Use `--binary PATH` to compare builds. Private addresses are enabled
  only for this local fixture.
* `python3 bench/docs.py` requires `tiktoken` and network access. It follows
  documentation links on Rust, Python and React, checks a marker in both MCP
  replies and counts their text tokens with `o200k_base`. Each tool makes its
  own request. The second may benefit from a warm connection. These numbers
  exclude the link lookup, JSON-RPC envelope, tool definitions and model output.
  The script tests the tool path without running a language model.

Run `python3 bench/gaps.py bench/corpus_results.json` after a paired run to
group misses and inspect the text counts for every URL. A script error is a
diagnostic signal, not proof of why content is missing. Without a Chrome
column, `corpus.py` reports absolute counts using a 400-character cutoff.

The Chrome phase saves a reusable `*.chrome.json` reference before starting
`mar`. A stalled mar batch is stopped after four page budgets without a
record (minimum 60 s). A missing URL or non-zero exit fails the measurement.
Run `python3 bench/test_corpus.py` for the offline harness checks.

See [17 December measurements](2026-12-17.md) for the 0.2.0 evaluation.

## Interactive sessions, public websites and model tasks

See [measurements and limitations](2026-12-18-agent.md). Run from the repository
root with Python 3.11+ and assertions enabled. Logs are JSON lines on stdout.
Keep credentials and viewer URLs out of logs. Build the binary first.

```bash
cargo build --release --locked --features mar-cli/browser-tls
python3 bench/session.py --binary target/release/mar
python3 bench/cloud.py --binary target/release/mar
python3 -m pip install websocket-client==1.9.2  # in a virtual environment
python3 bench/viewport.py
python3 bench/fleet.py --mode fields --count 100 --rounds 5
python3 bench/fleet.py --mode manual --count 100 --rounds 5
python3 bench/fleet.py --mode shop --count 100 --viewers 100 --rounds 5
python3 bench/fleet.py --count 4 --seconds 3600 --interval 1
```

The fleet uses one worker process per session and eight parallel commands.
Viewer tests connect WebSocket clients to distinct sessions and measure the
initial tree and subsequent updates. Use `--strict` to fail on the first
handshake timeout. Otherwise one timeout before opening may be retried.
A click or field edit is never retried. CPU and memory sampling uses Unix
`ps`. Start small. Check process, file descriptor and memory limits before
raising the count. The macOS memory pressure check can stop a run early.
Inspect `opened` and `metrics.active` in the output.

For the React fixture, install React and react-dom 19.2.7 and esbuild in an
isolated directory. Set `NODE_PATH` to its absolute node_modules directory.

```bash
fixture=$(mktemp -d)
"$NODE_PATH/.bin/esbuild" bench/react-fixture.jsx --bundle --platform=browser --minify --outfile="$fixture/react.js"
python3 bench/fleet.py --mode react --count 100 --rounds 5 --react-bundle "$fixture/react.js"
python3 bench/fleet.py --mode mixed --count 500 --rounds 5 --react-bundle "$fixture/react.js"
python3 bench/fleet.py --mode mixed --count 1000 --rounds 5 --react-bundle "$fixture/react.js"
```

### Engine adapters

`compare.py internet` opens public sites listed in the script. It does not call
a model. It records HTTP status, navigation time, snapshot bytes, the first
20,000 characters' count, marker matches and a process-tree RSS sample.
The text itself is discarded. Use `--engines mar` to run with MAR alone.
Add `--mar-scripts none` to launch MAR with `--no-js` or `--mar-scripts inline`
for `--no-external-scripts`. The default uses all supported scripts.

Chromium needs Node.js, playwright-core 1.61 and `MAR_CHROMIUM` pointing to
a compatible chrome-headless-shell executable (build 1248 in the report).
Set `NODE_PATH` to the directory containing playwright-core. BrowserD also
needs its own sources and dependencies. To build the test adapter from a
trusted local checkout, set `BROWSERD_DIR` to the BrowserD package root.

```bash
export NODE_PATH="$BROWSERD_DIR/node_modules"
export MAR_BROWSERD="$(mktemp -d)/browserd.cjs"
"$NODE_PATH/.bin/esbuild" "$BROWSERD_DIR/src/main.ts" --bundle --platform=node --format=cjs --target=node24 \
  --external:playwright-core --external:bufferutil --external:utf-8-validate --loader:.html=text --outfile="$MAR_BROWSERD"
python3 bench/compare.py internet > public.jsonl
```

The adapter rewrites the executable, workspace and profile paths in a
temporary copy of the bundle and enables Chromium sandboxing. It checks
the expected bundle format. Use a disposable environment for public pages.

### LadCraft dev

Only the following commands contact the dev inference endpoint. They can
consume model credits. Supply a short-lived `MAR_EVAL_TOKEN` through the
environment and set `MODEL_ID` to a model available to the caller. The
model receives synthetic tasks and tool results from the local test server.
Never pass a production credential. The script fixes the destination to
the LadCraft dev host. `ladcraft.py` discovers the actual MCP schema while
`compare.py agent` gives all engines the same five operations.

```bash
python3 bench/ladcraft.py --model-id "$MODEL_ID"
python3 bench/compare.py agent --model-id "$MODEL_ID" --engines mar chromium browserd > round1.jsonl
python3 bench/compare.py agent --model-id "$MODEL_ID" --engines browserd mar chromium > round2.jsonl
python3 bench/compare.py agent --model-id "$MODEL_ID" --engines chromium browserd mar > round3.jsonl
```
