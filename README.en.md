# mini-agent-reader

[![Release](https://img.shields.io/github/v/release/Blynskyniki/mini-agent-reader?label=release&sort=semver)](https://github.com/Blynskyniki/mini-agent-reader/releases/latest)
[![License: MIT](https://img.shields.io/github/license/Blynskyniki/mini-agent-reader)](LICENSE)
[![Русский](https://img.shields.io/badge/язык-Русский-informational)](README.md)

*[Читать по-русски](README.md)*

**MAR lets an agent and a person share a browser tab.** The agent finds
controls by name, acts on references and receives changes. A person can
watch the tab in Live View, take control and return it to the agent.
For one-off reading use `mar read` or `mar stream`.

[Cloud setup (Russian)](CLOUD.md) · [Sample MCP replies](examples/ladcraft-mcp.json) · [Measurements](bench/2026-12-18-agent.md)

[Download MAR for Linux, macOS and Windows](#install)

## Two views of one tab

```text
Agent  ←  JSON over MCP  →  MAR · DOM and QuickJS  ←  WebSocket  →  Live View
          roles and refs       shared tab state                   layout and input
```

Site JavaScript runs in MAR. The viewer's browser lays out a restricted copy
of the DOM with styles and permitted HTTPS assets. Site scripts cannot run in the
viewer. The model receives text tool results. The visual tree and frames stay
out of the conversation.

## Try it locally

Run from the repository root with Rust, Cargo and Python 3 installed.

```bash
cargo build --locked --release
python3 bench/cloud.py --demo --binary target/release/mar
```

Open the first temporary link for manual control. The second is read-only.
Leave the agent in control. After `ready`, enter the following line in the
same terminal.

```json
{"op":"find","query":"Save"}
```

Replace the placeholder with the button's current `ref` and use the returned
`revision`.

```json
{"op":"act","revision":1,"actions":[{"type":"click","ref":"REF_FROM_FIND"}]}
```

The label changes to **Saved**. Only one button changes in the reply.
Click **Взять управление** to take control, edit Search and click **Вернуть
агенту** to give it back. Enter `{"op":"snapshot"}` to see the new value.
Enter `quit` to stop the demo. This fixture simulates an agent over HTTP.

### Connect an MCP client

```json
{"mcpServers":{"mar":{"command":"/absolute/path/to/target/release/mar","args":["mcp"]}}}
```

This starts a private session. To watch the agent in an existing cloud
session, set `MAR_SESSION_URL` and `MAR_SESSION_KEY` for the MCP process and
open the corresponding `control` link. Keep viewer links and the admin
token out of the model's context. See [cloud setup](CLOUD.md#локальный-стенд-облачного-режима).

## Keeping agent context small

For server-rendered text, try
`{"op":"open","url":"https://example.com/","no_js":true,"compact":true}`
and a bounded `extract`. For interaction or a SPA, omit `no_js`. Leaving
read-only mode requires a new request and fresh references.

On an open page start with `{"op":"snapshot","compact":true,"viewport":true,"limit":8}`.
Rows use `[ref,role,name,properties?]`. Use `find` without the viewport filter
to search the page. Send the live reference and revision to `act`, then merge
`changed` and `removed` by reference. Refresh after manual control.
See [HTTP MCP and Live View](CLOUD.md) and the [12-site comparison, 45 agent trials and load tests](bench/2026-12-18-agent.md).

## What the agent receives

The trace below predates the semantic changes. A later check returned two
demo buttons. On that same tab, the search response took 426 bytes by default
and 229 bytes in compact mode. The page hit the 30-second load limit.

On 18 December 2026 we used the `browser` tool to open the Ladcraft demo
form without entering or submitting any data. Each line below is one tool's
arguments. Use live refs, including the full prefix, from your own run.

```jsonl
{"op":"open","url":"https://ladcraft.ru/","limit":2}
{"op":"find","query":"Заказать демо"}
{"op":"act","revision":1,"actions":[{"type":"click","ref":"cfba8efbaefdd1-e154"}]}
{"op":"snapshot","region":"cfba8efbaefdd1-e1834"}
```

Search returned four matches. We clicked the header button. The response in
`result.content[0].text` contained a JSON string. Selected fields follow.

```json
{
  "base":1, "revision":2, "ok":true, "resync":true,
  "changed":[
    {"name":"Закрыть","ref":"cfba8efbaefdd1-e1812","role":"button"},
    {"name":"","ref":"cfba8efbaefdd1-e1834","role":"form"},
    {"name":"Ваше имя","ref":"cfba8efbaefdd1-e1855","region":"cfba8efbaefdd1-e1834","role":"textbox","value":""}
  ]
}
```

`ok` confirms the action ran. The new form confirms the intended effect.
With `resync: true`, request a fresh snapshot before relying on the full tree.
For this task the form's `ref` as `region` was sufficient. The reply contained
four fields, two consent checkboxes, three links and a submit button with
the same label as the original button. Repeating the click by label would
have been ambiguous.

The [recorded replies](examples/ladcraft-mcp.json) used 106 tokens for open,
196 for find, 473 for the click and 558 for the form snapshot. Counts cover
only the compact text responses using o200k_base. The host agent manages
its own conversation history. Replace obsolete snapshots when possible.

While the user held control, even a snapshot returned MCP `isError: true`
with HTTP 409. After the user closed the form and released the tab, a fresh
search for the name field returned no matches at revision 3. Human actions
are visible to the agent through subsequent requests.

## MAR, Chromium and BrowserD

BrowserD here refers to LadCraft's Chromium service built on Playwright.

| Decision | MAR | Chromium via Playwright or CDP | BrowserD |
|---|---|---|---|
| Agent observations | Bounded JSON, deltas and Markdown | DOM, accessibility tree or screenshots as requested by the client | Interactive or full snapshot with refs, text and screenshots |
| Actions | Batches, refs and optional revision checks | Locators, input, events and waits | Service commands using refs and keys |
| Human view | Client-rendered DOM with takeover | Browser window or a separately integrated stream | Chromium frames and built-in handover |
| Best fit | Many small sessions on known sites | Complex web apps, visual fidelity and PDF | Supervised Chromium workflows in LadCraft |
| Trade-off | Partial APIs and CSS, possible layout differences | Client must implement observation budgets and handover | Requires Chromium and may need a fresh snapshot after actions |

[Local measurements](bench/2026-12-18.md) with 100 small test forms showed
10,165 KiB mean worker RSS and 0.60 ms p95 HTTP fill latency on one tab.
The reader met its text threshold on 237 of 297 Chrome reference pages.
These figures do not measure interactive task success or BrowserD costs.
See [Headless Chrome](https://developer.chrome.com/docs/automation-and-testing/headless)
and [Playwright actionability](https://playwright.dev/docs/actionability).

The reader benchmarks below predate the interactive build. Binary size and
session costs are measured separately.

```
$ mar read https://example.com/spa-page
# Deploying without downtime

Rolling deploys work by never taking the whole fleet out of rotation at once…
```

## What it costs

Every figure below is measured, not estimated. The harness is in `bench/`: the
same local pages are served to both engines, each gets a fresh process per page,
time runs from spawn to exit, and peak memory comes from the kernel through
`/usr/bin/time` rather than from either program's own accounting. Median of five
runs, first discarded as a warm-up.

The comparison is against `chrome-headless-shell` 150, which is Chromium's
lightest and fastest path: no interface, no GPU process. Full Chromium through
Puppeteer costs more.

```bash
python3 bench/fixtures.py 8760 &     # the local pages
python3 bench/run.py                 # the comparison
```

### One page, one process

M-series Mac, release build. `mar fetch` and `chrome --dump-dom` do the same
thing: run the scripts and print the resulting DOM.

| Page | mar | Chromium | ratio |
|---|---|---|---|
| Article, 15 KB | **9 ms / 6 MB** | 167 ms / 68 MB | 18× time, 11× memory |
| Client-rendered with `fetch` | **10 ms / 7 MB** | 139 ms / 67 MB | 14× / 10× |
| Work spread over 3 s | **9 ms / 7 MB** | 123 ms / 66 MB | 14× / 9× |
| Large page, 145 KB | **10 ms / 7 MB** | 151 ms / 78 MB | 15× / 11× |

The harness checks that both engines did the same work: it looks in each
engine's output for a marker that only appears once the scripts have run. For
the client-rendered case that is text arriving from `fetch`; for the deferred
page it is the sixth chunk, appended three seconds in. Both engines find both
markers, so the timings compare equal amounts of work rather than two different
ones.

### Startup and size on disk

| | mar | chrome-headless-shell |
|---|---|---|
| Cold start | **4.2 ms / 2.3 MB** | 11.9 ms / 5.8 MB |
| On disk | **6.0 MB** (9.6 MB with `browser-tls`) | 193 MB |

The 30× disk difference has practical consequences: container image size,
deployment time, CI cache volume.

### As a service

The figures above include process startup on every page. A service starts once,
and the picture changes:

```
60 client-rendered pages on 4 workers in 93 ms  =  645 pages/sec, 1.6 ms each
```

### Real sites

Here the wall time includes the network and says more about the site than the
engine. So does most of the memory now: the engine runs the page's
application — every chunk it loads, every worker it starts — and a news front
page ships a great deal of both. What is left of the table's earlier, smaller
numbers is the pages that ship little.

| Site | total | render | memory | extracted | scripts |
|---|---|---|---|---|---|
| example.com | 316 ms | 4 ms | 7.7 MB | 125 chars | 0 |
| lenta.ru | 522 ms | 405 ms | 38.1 MB | 14,469 | 14 |
| ria.ru | 928 ms | 637 ms | 29.4 MB | 8,131 | 66 |
| habr.com | 7.6 s | 6.7 s | 67.2 MB | 1,102 | 9 |
| gosuslugi.ru | 3.0 s | 757 ms | 43.0 MB | 0 | 3 |
| docs.python.org | 861 ms | 380 ms | 14.3 MB | 12,316 | 12 |
| Wikipedia, long article | 1.2 s | 732 ms | 46.9 MB | 91,550 | 4 |
| MDN | 7.2 s | 6.9 s | 18.4 MB | 2,002 | 5 |

habr.com is the cost of running an application: its front page pulls forty
chunks from its CDN, one import at a time, and runs them. MDN is the same
story with a search index. Neither yields more text than the server-rendered
markup already held, which is why `mar read` keeps that markup when the
scripts leave less behind — but the scripts still have to run to find out.

The gosuslugi.ru row is shown deliberately, and it is not what it looks like.
The site does not serve the portal at all. It serves a 9 KB interstitial whose
one script computes a CRC32 proof of work, sets a cookie and reloads, and only
then is the real page served. That is where the seconds go, and it is the one
page in the table where an interpreter without a JIT is genuinely the wrong
tool. It does get through inside the default budget now; nothing is extracted
even then, because the portal draws its body from a JavaScript challenge of its
own after the first.

Wikipedia is the memory ceiling for a document: a page over a megabyte costs
47 MB, which is what Chromium spends on an empty tab.

### Coverage

Speed is worth nothing on a page that comes out blank, so there is a second
harness: `bench/corpus.json`, 453 live sites — the top of the Tranco list with
infrastructure, parked and duplicate hosts removed, plus the Russian web and a
set of client-rendered applications — read by `chrome-headless-shell` and by
`mar` in the same session, reduced to visible text the same way — script, style
and consent dialogs removed, since a cookie banner is text a browser shows and a
reader never wants — and compared. A page "reads" at 60% of Chrome's text or
more.

The table below is from September 2026. In the [17 December run](bench/2026-12-17.md), Chrome read 297 of 453 pages. Of those, the `browser-tls` build read 236 (79.5%) and rustls read 230 (77.4%).

| | reads | of what Chrome read |
|---|---|---|
| Chrome | 336 / 453 | — |
| mar, rustls handshake | 278 | 83% |
| mar, `browser-tls` | 285 | 85% |

Most of the rest is a bot check that decides on the browser itself rather than
on the handshake. Runs differ by a few pages either way: one proxy, six pages
at once, and a fifteen-second budget. `python3 bench/corpus.py --chrome`
reproduces the table.

### Where the difference comes from

Three sources, in order of contribution.

**On-demand rendering.** The reader skips rasterization and compositing.
Markdown extraction uses the document directly.

**A virtual clock.** A page spreading its work over three seconds of timers
settles in microseconds, because time only advances when nothing else is
runnable. Chromium has a comparable mechanism, `--virtual-time-budget`, and it
is enabled in the comparison above — without it the gap on that row would be
400×, not 17×.

**An arena DOM.** Nodes live in a flat `Vec` addressed by a 32-bit index, with
no per-node reference counting. Dropping a document is one walk rather than a
cascade of counters.

## Russian sites out of the box

`gosuslugi.ru`, `mos.ru` and others present certificates issued by the Russian
Ministry of Digital Development. No browser or operating system ships that root,
so an ordinary client cannot open those sites at all: the connection fails
during the handshake, before any HTTP is exchanged.

Both certificates are bundled into the binary — but not into the default trust
set. A connection is verified against the public roots first, and only if that
fails is it retried against the extended set. An authority run by a government
can issue a certificate for any domain, so trusting one unconditionally would
let it intercept every site. This ordering means the bundled root can rescue a
site that would otherwise fail, and can never override one that already works.

In practice this covers five or more major sites that do not open at all
without the bundled roots. Verified by comparing `--trust public-only` against
the default: `sberbank.ru`, `vtb.ru`, `alfabank.ru`, `mkb.ru`, `rzd.ru`.

```bash
mar certs                    # what is bundled, and until when
mar read https://www.gosuslugi.ru/
mar read https://sberbank.ru/
```

Change the order with `--trust public-only | combined | none`, and add your own
roots with `--ca-bundle <file>`.

Legacy encodings are handled too: `windows-1251` and `koi8-r` are detected in
the order the HTML spec prescribes — byte order mark, header, `<meta>`, then the
bytes themselves.

## What it is

Six crates, each usable on its own.

- **`mar-dom`** — HTML parsing and an arena DOM. Nodes live in a flat `Vec`
  addressed by a 32-bit index, with no per-node reference counting. CSS matching
  is delegated to Servo's `selectors`, so `:has`, `:is` and `:nth-child` work.
- **`mar-js`** — QuickJS with DOM bindings, a virtual-clock event loop, and a
  JavaScript prelude that builds the browser environment.
- **`mar-net`** — HTTP with browser-shaped headers, spec-order charset sniffing,
  bundled root certificates, and a policy layer that blocks private address
  space.
- **`mar-extract`** — Readability-style article detection, metadata, Markdown.
- **`mar-cdp`** — a Chrome DevTools Protocol endpoint, so Puppeteer, Playwright
  and chrome-remote-interface work unchanged.
- **`mar-cli`** — the `mar` binary, the HTTP server and the CDP server.

## Design

**Geometry.** Interactive tabs use Taffy for block, flex and grid geometry.
DOM mutations invalidate cached boxes. The reader retains approximate bounds
and CDP retains its coordinate registry for synthetic input. Visual output
is available through `mar cloud`.

**Thin native surface, thick JavaScript prelude.** Rust binds only what needs
the document, the page state or the network: about thirty functions. `Event`,
`classList`, `style`, `fetch`, `XMLHttpRequest`, `URL`, `localStorage`, `Intl`,
the element interfaces `instanceof` needs, `MessageChannel`, `TreeWalker` and
the rest are written in JavaScript on top of that — roughly two hundred names.
Closing a gap for a site that does not render usually means editing
`prelude.js`, not the engine.

Arguments cross that surface the way the DOM says they do. `setAttribute('x',
42)` and `el.className = 1` are ordinary code, so a string parameter takes
`ToString(value)` rather than refusing anything that is not already a string.

**The parser is the web's, not the spec's, where the two disagree.** QuickJS
is vendored with one change: `for (f() in o)` parses, runs the call, and throws
a ReferenceError only when there is a key to assign, which is what V8 does.
A bot check wraps `for (f() in [])` in `try/catch` to tell a browser from
another engine, and an engine that refuses to parse it fails the whole script.

**Classic scripts run in sloppy mode**, because that is what a `<script>` is.
Under strict mode an assignment to an undeclared name is a ReferenceError, and
that is not a corner case: React's streaming markup bootstraps itself with bare
`$RC = function(...)` assignments, so a strict engine silently loses every
suspense boundary on every server-rendered React page.

**Modules are the host's job too.** An `import` is resolved against the
importing module's URL — or through the page's `<script type="importmap">`,
which is what gives `import '@wordpress/interactivity'` somewhere to go — and
fetched through the same seam as every other subresource, on the same budget.
QuickJS asks for it synchronously, part-way through the module that imported
it, which is exactly what a blocking provider and a virtual clock are for. A
module's body runs inside a promise, so a throw on its first line is watched
for rather than lost — otherwise an application that died immediately looks
like one that rendered nothing on purpose. `import.meta.url` is set, because
`new URL('.', import.meta.url)` is how a bundle finds its own assets.

**A script the page inserts runs.** Webpack loads every lazy chunk by
appending a `<script src>`, a tag manager loads everything that way, and a page
whose inserted scripts never ran is a page whose application never started. An
inserted script is fetched and run with `document.currentScript` pointing at
it, fires `load` or `error` on its element, and a submitted form is a
navigation — a POST with a body when the form says so, which is how a
single-sign-on redirect chain gets through.

**A node is one object.** The same element is the same JavaScript object every
time the page reaches it, so a `WeakMap` keyed by element, an expando such as
`el.__reactFiber$…`, and `a.parentNode === b.parentNode` all behave. Each node
comes out of the bridge with the prototype for its tag — `HTMLDivElement`,
`HTMLTemplateElement`, `Text` — chained the way the DOM chains them, and each
member sits on the interface that defines it: `firstChild` on `Node`,
`innerHTML` on `Element`, `src` on `HTMLScriptElement`, `host` on
`ShadowRoot`. A polyfill that reads a descriptor off one prototype and writes
its own there — ShadyDOM, which YouTube forces on even in Chrome; a consent
manager that gates scripts by patching `src` — finds what it expects where it
expects it, and a text node does not answer to `innerHTML`.

**A virtual clock.** Timers sit in a heap keyed by due time. When microtasks are
drained and no network call is outstanding, the clock jumps to the next timer.
Wall-clock time is never spent waiting. Timers past a horizon never fire, which
stops a polling page from staying alive forever. On a corpus of real sites this
saves nothing on the median page — the median page is waiting on the network —
and more than a second on one in eight.

**The engine never opens a socket.** It calls a `NetworkProvider` the host
installs, so policy lives in one place and tests run offline against canned
responses.

**Requests overlap, because a browser's do.** `Promise.all([fetch(a), fetch(b)])`
means two requests in flight, not two in a row, and on a page with a hundred of
them the difference is most of the wall clock. So `fetch` and asynchronous XHR
hand the request to the host and return a promise; the settle loop delivers each
answer as it lands, and a page with a request outstanding is not a settled page.
A synchronous XHR and an `import` still block, because they block in a browser
too.

Everything a page announces before running — `<script src>`, `modulepreload`,
`preload as=script` — is fetched together up front, and each module's own
imports are scanned out of its source and started before the engine asks for
them. A hundred subresources cost roughly one round trip's latency instead of a
hundred.

**Everything is bounded.** JS heap ceiling, stack ceiling, wall-clock budget,
virtual-time horizon, timer-callback budget, subresource-request budget, console
byte budget. A page that misbehaves is truncated and reported as truncated.

The wall-clock budget bounds the page and not merely its script loop: fetching
the page's code, loading its modules, following a navigation it asked for and
the scripts themselves all come out of the same number. And the interpreter
honours it — `while (true) {}` is stopped mid-instruction rather than waited
out, which a budget checked only between callbacks can never do.

## Install

Each push to `main` starts a build. GitHub Actions publishes a
[new release](https://github.com/Blynskyniki/mini-agent-reader/releases/latest) once all six archives pass their checks.
On macOS choose ARM64 for Apple Silicon or x64 for Intel.

| System | x64 | ARM64 |
|---|---|---|
| Linux (glibc) | [x64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-x86_64-unknown-linux-gnu.tar.gz) | [ARM64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-aarch64-unknown-linux-gnu.tar.gz) |
| macOS | [x64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-x86_64-apple-darwin.tar.gz) | [ARM64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-aarch64-apple-darwin.tar.gz) |
| Windows | [x64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-x86_64-pc-windows-msvc.tar.gz) | [ARM64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-aarch64-pc-windows-msvc.tar.gz) |

Compare your archive to [SHA256SUMS](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/SHA256SUMS) using
`sha256sum` on Linux, `shasum -a 256` on macOS or `Get-FileHash` in PowerShell.
Extract it and run `./mar --version` or `.\mar.exe --version`.
Windows ARM64 uses rustls. The other builds enable `browser-tls`.

For Node.js set `MAR_BINARY` to the extracted executable. Without this override
the npm installer downloads the matching version and verifies its SHA-256.

From source:

```bash
cargo build --release    # ~30s, no system dependencies beyond a C compiler
```

## Command line

Read a page as Markdown:

```bash
mar read https://example.com/article
```

With metadata as YAML front matter, or as one JSON object:

```bash
mar read https://example.com/article --format full
mar read https://example.com/article --format json
```

Skip JavaScript when the page is server-rendered, which is much faster:

```bash
mar read https://example.com/article --no-js
```

Get the rendered HTML, with a cost report on stderr:

```bash
mar fetch https://example.com/ --report
```

Ask the settled page a question:

```bash
mar eval https://example.com/ "[...document.querySelectorAll('h2')].map(h => h.textContent)"
```

Take something other than the HTML — the visible text, the links, every
subresource the page refers to, or the response body with nothing done to it:

```bash
mar fetch https://example.com/ --dump text
mar fetch https://example.com/ --dump links
mar fetch https://example.com/ --dump assets     # one JSON object per line
mar fetch https://example.com/logo.png --dump original -o logo.png
```

`assets` is read off the settled document rather than off the requests that were
made, because most of what a page refers to is images, fonts and stylesheets
this browser never fetches, and what it *would* pull in is the interesting part.
`original` parses nothing, which makes it the only mode that works on a URL that
is not a page.

Read many pages at once. The per-page cost of starting a process disappears
here: the engine starts once and the workers share its connections and cookies.

```bash
mar scrape https://a.example/ https://b.example/ --concurrency 8
cat urls.txt | mar scrape - --shape eval --eval "document.title"
```

One JSON object per line, emitted as pages finish rather than in the order
given, so a slow page never holds up the ones behind it. A page that failed is a
line carrying an `error`, not a missing line: diffing the input against the
output should account for every URL.

## Model Context Protocol

```bash
mar mcp
```

The `browser` tool retains tabs and acts on element references. In local
mode, `read`, `fetch_html`, `evaluate`, `links` and `metadata` are also available
for independent URL requests. [Session protocol and remote MCP](CLOUD.md).

```json
{
  "mcpServers": {
    "mar": { "command": "mar", "args": ["mcp"] }
  }
}
```

The global safety flags are fixed before the first message is read: a client can
narrow what a page costs, and cannot widen what it is allowed to reach.

## HTTP server

```bash
mar serve --bind 127.0.0.1:3000 --workers 4
```

```
POST /read   {"url": "...", "max_chars": 4000, "images": false}
POST /html   {"url": "..."}
POST /eval   {"url": "...", "expression": "..."}
GET  /health
```

Each worker renders one page at a time. Twelve concurrent requests against a
local page complete in about 40 ms on three workers.

## Chrome DevTools Protocol

```bash
mar cdp --bind 127.0.0.1:9222
```

Existing Puppeteer or Playwright code points here unchanged:

```js
import puppeteer from 'puppeteer-core';

const browser = await puppeteer.connect({
  browserWSEndpoint: 'ws://127.0.0.1:9222',
});
const page = await browser.newPage();
await page.goto('https://lenta.ru/');

await page.title();
await page.evaluate(() => document.querySelectorAll('a').length);
await page.$$eval('h2', els => els.map(e => e.textContent));
await page.content();
```

Verified against unmodified `puppeteer-core`: `connect`, `newPage`, `goto`,
`title`, `evaluate` with arguments, `$`, `$$`, `$eval`, `$$eval`,
`elementHandle.evaluate`, `content` and `close` all work. That needed real
remote object handles, `Runtime.getProperties`, and honouring `awaitPromise`, so
asynchronous code inside `evaluate` genuinely waits for its result.

Requests can be intercepted, which is the point at which this stops being a
reader and starts being usable for tests: block the third-party bundle, serve a
fixture instead of the API, fail one request and see what the page does.

```js
await page.setRequestInterception(true);
page.on('request', (r) =>
  r.url().includes('/analytics') ? r.abort()
  : r.url().includes('/api/') ? r.respond({ status: 200, body: fixture })
  : r.continue());
```

The document request is intercepted too, so mocking the page itself works. It
sits at the seam where the engine hands a request to whatever the host installed
— the engine never opens a socket — and a pause that is never answered ends at
the page's existing wall-clock budget rather than hanging it.

`page.click()` and `page.type()` work, which needed more than dispatching an
event: Puppeteer measures an element and clicks a coordinate, and with no layout
every centre is the same point. Elements are handed synthetic rectangles from an
imaginary grid while a client is measuring, and the click is hit-tested against
those. `Network.getResponseBody`, `Storage.getCookies` and `Storage.setCookies`
are there as well.

Response-stage interception (`Fetch.continueResponse`, `continueWithAuth`) is
not, and returns a clear error rather than silently never pausing. So does a
method that needs the renderer: `Page.captureScreenshot` and `Page.printToPDF`
say what is missing instead of handing back a blank image.

## JavaScript

```js
import { read, evaluate, createReader, launch } from 'mini-agent-reader';

// One page, one process.
const article = await read('https://lenta.ru/');
console.log(article.title, article.length, article.report.total_ms);
console.log(article.content);          // Markdown

// Ask the page a question.
const count = await evaluate('https://example.com/', 'document.links.length');

// A long-running server: one startup, reused connections and cookies.
const reader = await createReader({ workers: 4 });
const pages = await Promise.all(urls.map(u => reader.read(u)));
await reader.close();

// A CDP endpoint for Puppeteer.
const mar = await launch();
const browser = await puppeteer.connect({ browserWSEndpoint: mar.wsEndpoint });
```

TypeScript types ship with the package.

## Looking like a browser

Requests are browser-shaped at the HTTP level, and that includes the ones the
page itself makes through `fetch` or `XMLHttpRequest`:

- the real page URL as `Referer`, not just its origin;
- `Origin` on script-initiated requests;
- a correct `Sec-Fetch-Site`: `same-origin`, `same-site` or `cross-site`;
- `Sec-Fetch-Dest` and `Sec-Fetch-Mode` matching the request type;
- the full `Sec-CH-UA`, `Accept` and `Accept-Language` set;
- no `Content-Length` on a bodyless GET, which browsers never send;
- one cookie jar shared between the document and its subresources, which
  `document.cookie` reads from and writes to like a browser's.

That last one is what gets past a JavaScript challenge. A page that computes
something, sets a cookie and calls `location.reload()` is served the real thing
on the second request — which also means a repeat of a URL counts as a loop only
when the cookies are unchanged too, because otherwise it is a different request.

The handshake can look like a browser's too. A build with the `browser-tls`
feature speaks TLS and HTTP/2 through BoringSSL exactly as a current Chrome
does — cipher order, extension set, GREASE, ALPS, the HTTP/2 SETTINGS frame —
so JA3, JA4 and Akamai's HTTP/2 fingerprint all match, and `navigator.userAgent`
says the same version the handshake does. On the corpus this is what opens
reddit, x.com, tass.ru, lamoda.ru, mvideo.ru, target.com and g1.globo.com,
each of which refuses rustls' handshake outright.

```bash
cargo build --release --features browser-tls   # needs cmake and a C++ compiler
mar read https://www.reddit.com/r/rust/
mar --no-impersonate read https://example.com/  # rustls' own handshake
```

What it does not do is solve a challenge. Cloudflare's "Just a moment" page
and Akamai's "Access Denied" decide on more than the handshake — they run
JavaScript that measures the browser — and a matching fingerprint gets the
challenge served rather than the page. A proxy still works for whatever the
build lacks:

```bash
mar --proxy socks5://127.0.0.1:1080 read https://example.com/
```

A proxy that will not parse fails every request rather than quietly going
direct: silently falling back is how a scrape leaks the address it was trying
not to use. With no `--proxy`, `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY` from
the environment are honoured, the way `curl` and a browser honour them.

## Safety

Requests to loopback, private, link-local and other reserved ranges are refused
by default, `localhost` included, and only `http` and `https` are allowed. A
rendering service fetches URLs its caller chose and then runs scripts that
choose more; without this, `http://169.254.169.254/` reads cloud credentials on
the caller's behalf. Pass `--allow-private` for local development, and
`--allow-host` to restrict fetching to a set of domains.

Scripts cannot navigate the host anywhere by themselves. A `location.href`
assignment or a `location.reload()` is recorded and followed only because a
browser would, bounded to three hops with loop detection, and subresource
requests to known trackers are refused.

`--obey-robots` asks each site's `robots.txt` before fetching a page from it,
once per host. Documents only: `robots.txt` governs what a crawler may go and
read, not which stylesheet a page it was already allowed to read pulls in.

## Limits

Known and deliberate:

- **Pixel fidelity and PDFs.** Cloud screenshots are schematic PNGs.
- **TLS fingerprint only with `browser-tls`.** The default build's handshake
  is rustls, and a site that decides from the handshake alone can tell. The
  feature costs a BoringSSL build; `--proxy` is the other way around it.
- **No WebSocket, WebGL or media.** They construct without throwing and do
  nothing. A canvas hands out a 2D context with text measurement and no pixel output,
  which is enough for the libraries that open one at import time.
- **Workers share the thread.** A `Worker` runs its script in the page's
  interpreter, inside a scope that hides `window` and `document` and supplies
  `self`, `postMessage` and `importScripts`; messages cross on the next turn
  of the loop. A bot check that hashes in a worker gets its answer, and
  `crypto.subtle.digest` computes SHA-1 and SHA-256 for it. Nothing runs in
  parallel, so a worker that spins waits for the same budget as the page.
- **Custom elements upgrade in the light DOM only.** `customElements.define`
  runs the class's constructor against every element with that name,
  `connectedCallback` and `attributeChangedCallback` included, and the
  callback keeps firing as observed attributes change. A constructor that
  swaps the element's prototype for a transpiled class's — the ES5 shim
  Polymer ships — keeps what it chose. What a component renders into a shadow
  root is not the page's text, so a page built entirely from shadow-DOM
  components still reads as its light DOM; a page that runs the ShadyDOM
  polyfill composes into the light DOM and reads. YouTube does exactly that,
  and its application shell now renders; its feed still does not.
- **CSS coverage.** Interactive layout implements a [subset of CSS](CLOUD.md).

- **No locale database.** `Intl` is a shim with English and Russian tables and
  a neutral fallback for every other language, because QuickJS is built without
  ICU. Dates and prices come out plausible rather than exact. It is a shim and
  not an omission for one reason: without any `Intl` at all, a page that formats
  a single price throws inside its render and paints nothing.
- **Trackers are not fetched.** Analytics, ad exchanges and chat widgets are
  skipped by domain: they cost a request each and change nothing a reader will
  see. Everything else the page asks for is fetched, wherever it is hosted,
  because an application's own bundle and API routinely live on other hosts.
- **Non-HTML is not parsed.** A PDF or an image is refused with a clear
  message rather than served as text.
- **Extraction is heuristic.** A page with no clear article is reported with
  `low_confidence: true` rather than guessed at.

## Testing

```bash
cargo test
```

144 tests cover DOM structure and serialization round-trips, CSS
selector semantics, charset sniffing in the spec's precedence order (including a
regression for double-decoded koi8-r), SSRF policy, which hosts count as the
same site, `robots.txt` grouping and longest-match precedence, the cookie jar
the page shares with the client, article extraction, a CDP session driven end to
end including request interception and synthetic input, the MCP protocol
framing, and end-to-end rendering with promises, `fetch`, the virtual clock,
sloppy-mode globals, `Intl`, the element interfaces `instanceof` needs,
`document.currentScript`, error isolation and the runaway-page budget. None
touch the network.

## Licence

MIT.
