# Release notes

## 0.2.0

Changes since v0.1.0

- Share a tab between an agent and a person with mar cloud, Live View,
  HTTP MCP, compact updates, viewport filtering and read-only navigation.
- Build and verify six native release archives for Linux, macOS and
  Windows on x64 and ARM64. Check SHA-256 before npm extraction.

- Serve the reader over MCP with `mar mcp`, process URL lists with
  `mar scrape`, or use the Node.js wrapper. The npm installer now starts
  correctly and skips downloading a binary when `MAR_BINARY` is set.
- Run ES modules and workers, handle custom elements and load deferred
  sections. CDP clients can intercept requests and interact with the page.
- Keep a page's preloads local to it and run scripts that have already
  downloaded when the fetch budget expires. Release outstanding evaluation
  timers on teardown, including when a CDP page is closed or replaced.
- Support link relation checks, indexed token lists, worker startup after
  object URL revocation and SVG stroke length estimates. Curves and arcs
  use endpoint distances. Layout and drawing remain outside the engine.
- Report unhandled promise rejections and console errors. The
  [benchmark suite](bench/README.md) includes MCP workloads and a breakdown
  of missed pages.

The npm package expects release archives for the same version on GitHub.
For local installs, set `MAR_BINARY` to an absolute path to the release build.
