# MAR · Mini Agent Reader

[![CI](https://github.com/Blynskyniki/mini-agent-reader/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Blynskyniki/mini-agent-reader/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Blynskyniki/mini-agent-reader)](https://github.com/Blynskyniki/mini-agent-reader/releases/latest)
[![MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[Русский](README.md)

**A browser for AI agents that lets you watch and take over.** The agent
opens a site, finds controls and interacts with them through MCP. You see
the same tab in Live View and can hand it back when you're done.

[Download](#install) · [Connect an agent](#connect-via-mcp) · [Run the demo](#live-view) · [Compare engines](#mar-chromium-and-browserd)

| After a click on **Save** | What the server sends |
|---|---|
| **To the agent** | One changed row with the label `Saved` and a new revision |
| **To the viewer** | An update to the button in Live View |

MAR keeps the DOM on the server and runs page scripts in QuickJS. Your browser
receives allowed nodes, styles and images, then lays out and paints the page.
Site scripts are disabled in Live View. The model works with element references
and short JSON responses.

## Install

Download the archive for your system. Choose ARM64 for Apple Silicon.

| System | x64 | ARM64 |
|---|---|---|
| Linux (glibc) | [x64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-x86_64-unknown-linux-gnu.tar.gz) | [ARM64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-aarch64-unknown-linux-gnu.tar.gz) |
| macOS | [x64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-x86_64-apple-darwin.tar.gz) | [ARM64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-aarch64-apple-darwin.tar.gz) |
| Windows | [x64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-x86_64-pc-windows-msvc.tar.gz) | [ARM64](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/mar-aarch64-pc-windows-msvc.tar.gz) |

Check your archive against [SHA256SUMS](https://github.com/Blynskyniki/mini-agent-reader/releases/latest/download/SHA256SUMS) with
`sha256sum` on Linux, `shasum -a 256` on macOS or `Get-FileHash` in PowerShell.
Extract the archive and run these commands from its directory.

```bash
./mar --version
./mar read https://example.com/ --no-js
```

Use `.\mar.exe` on Windows. The second command returns Markdown.
The remaining examples assume that `mar` is on your `PATH`.

<details>
<summary>Build from source and release binaries</summary>

Install stable Rust, Cargo and a C compiler.

```bash
git clone https://github.com/Blynskyniki/mini-agent-reader.git
cd mini-agent-reader
cargo build --locked --release
./target/release/mar --version
```

For browser-style TLS add `--features mar-cli/browser-tls`. This requires
CMake, a C++ compiler and NASM on Windows x64. Prebuilt binaries use this
feature except on Windows ARM64, which uses rustls.

Each push to `main` starts a [release build](.github/workflows/release.yml).
GitHub Actions tests all six binaries and publishes the archives with
`SHA256SUMS`. Set `MAR_BINARY` to an absolute binary path to use a local
executable with the [Node.js wrapper](npm/).

</details>

## Connect via MCP

Set the absolute path to your executable in your MCP client configuration.

```json
{
  "mcpServers": {
    "mar": {
      "command": "/absolute/path/to/mar",
      "args": ["mcp"]
    }
  }
}
```

Restart the client and try a task.

> Open ladcraft.ru and find the demo request form. List its required fields.
> Leave the form open. Do not fill or submit anything.

This starts a private session for the agent. To watch it,
[create a cloud session](CLOUD.md#локальный-стенд-облачного-режима),
pass its `MAR_SESSION_URL` and `MAR_SESSION_KEY` to the `mar mcp` process
and open the matching `control` link. Keep keys and viewer links out of model messages.

## What the agent receives

The `browser` tool keeps the tab alive across calls. On the demo page, find
a button by its label.

```json
{"op":"find","query":"Save","compact":true}
```

The response includes the element reference, role, name and region.
References are abbreviated here for readability.

```json
{"tab":1,"revision":1,"elements":[["d1-e14","button","Save",{"region":"d1-e7"}]]}
```

Click using the current revision.

```json
{"op":"act","revision":1,"compact":true,"actions":[{"type":"click","ref":"d1-e14"}]}
```

The response confirms which button changed.

```json
{"ok":true,"tab":1,"base":1,"revision":2,"completed":1,"changed":[["d1-e14","button","Saved",{"region":"d1-e7"}]]}
```

Use full references from your own session. Merge `changed` and `removed`
by reference. Request a fresh `snapshot` after `resync:true` or a manual
handover. A `truncated:true` result may be incomplete.

| Goal | Call |
|---|---|
| Read HTML without scripts | `{"op":"open","url":"https://example.com/","no_js":true}` |
| Read a Markdown excerpt | `{"op":"extract","limit":1200}` |
| Open an interactive page | `{"op":"open","url":"https://ladcraft.ru/","compact":true}` |
| Get up to eight elements in the viewport | `{"op":"snapshot","viewport":true,"limit":8,"compact":true}` |
| Search the entire page for a button | `{"op":"find","query":"Заказать демо","compact":true}` |

To interact after a read-only `no_js` open, reopen the URL without the flag
and get fresh references. The [recorded Ladcraft session](examples/ladcraft-mcp.json)
shows the steps from finding the button to opening the form.

## Live View

From the repository root, run the demo with Python 3 and MAR on your PATH.
The demo serves a local form and needs no model, API token or external website.

```bash
python3 bench/cloud.py --demo --count 1 --binary mar
```

1. Open the first printed URL. The second URL is for viewing only.
2. After `ready`, enter the `find` request above. Use its `ref` and `revision`
   in the `act` request. Watch **Save** change to **Saved**.
3. Click **Взять управление** (take control), edit **Search**, then click
   **Вернуть агенту** (return control).
4. Enter `{"op":"snapshot"}`. Check the new value and `control_returned:true`.
   Enter `quit` to stop the server.

## MAR, Chromium and BrowserD

MAR works well for keeping many sessions open, reading and filling forms.
For precise geometry, Canvas and complex browser APIs, choose Chromium or
BrowserD, LadCraft's Playwright-based service.

| Median on public sites | MAR | Chromium | BrowserD |
|---|---:|---:|---:|
| Process tree RSS | **60 MiB** | 503 MiB | 538 MiB |
| Agent snapshot | **4.2 KB** | 44.5 KB | 16.6 KB |
| Time to snapshot and text | 2.54 s | **0.45 s** | 1.81 s |

Each engine found the expected phrase on 10 of 12 sites. Medians cover the
11 HTTP 200 responses. Readiness criteria and snapshot detail vary by engine.
These timings exclude client-side painting.

On one machine, workers for **1,000 open sessions** used 8.45 GiB of summed
RSS. At eight concurrent requests, 95% of commands completed in 5.59 ms or
less. This load test used synthetic local pages.

[Methodology, 45 agent trials and load tests](bench/2026-12-18-agent.md) · [Rendering checks](bench/2026-12-18-live-view.md)

## Documentation

- [Sessions, HTTP MCP, credentials and manual control](CLOUD.md) (Russian)
- [CLI, HTTP and CDP](REFERENCE.en.md) · [Streaming](CLOUD.md#потоковое-чтение)
- [Engine limits](REFERENCE.en.md#limits) and [safety](REFERENCE.en.md#safety)
- [Benchmark instructions](bench/README.md) and [changelog](CHANGELOG.md)
