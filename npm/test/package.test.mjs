import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { binaryPath, version, createReader } from '../lib/index.js';

test('packed npm module and CLI use the supplied binary', (t) => {
  const cwd = mkdtempSync(join(tmpdir(), 'mar-package-'));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const env = { ...process.env, MAR_BINARY: binaryPath() };
  const npm = (...args) => execFileSync(process.execPath, [process.env.npm_execpath, ...args],
    { cwd, env, encoding: 'utf8' });
  const archive = npm('pack', process.cwd(), '--silent', '--offline').trim();
  npm('install', '--offline', '--no-audit', '--no-fund', '--ignore-scripts=false', join(cwd, archive));
  const run = (...args) => execFileSync(process.execPath, args, { cwd, env, encoding: 'utf8' }).trim();
  const expected = 'mar ' + process.env.npm_package_version;
  assert.equal(version(), expected);
  assert.equal(run('--input-type=module', '-e',
    "import {version} from 'mini-agent-reader'; console.log(version())"), expected);
  assert.equal(run('node_modules/mini-agent-reader/scripts/bin.js', '--version'), expected);
});

test('HTTP reader handles concurrent reads and evaluates a page after them', async (t) => {
  const site = createServer((_, res) => {
    res.writeHead(200, { 'Content-Type': 'text/html' });
    res.end('<title>Setup</title><body><p>Reader setup</p></body>');
  });
  site.listen(0, '127.0.0.1');
  await once(site, 'listening');
  t.after(() => site.close());
  const url = `http://127.0.0.1:${site.address().port}/`;
  const reader = await createReader({ workers: 2, allowPrivate: true });
  t.after(() => reader.close());
  const pages = await Promise.all([reader.read(url), reader.read(url), reader.read(url)]);
  assert.deepEqual(pages.map(page => page.title), ['Setup', 'Setup', 'Setup']);
  assert.equal(await reader.evaluate(url, 'document.title'), 'Setup');
});

test('a late script does not discard ready scripts or leak preloads to the next page', async (t) => {
  let revision = 0;
  const site = createServer((req, res) => {
    if (req.url === '/ready.js') {
      res.writeHead(200, { 'Content-Type': 'application/javascript' });
      res.end("document.title = 'Ready'");
    } else if (req.url === '/slow.js') {
      res.writeHead(200, { 'Content-Type': 'application/javascript' });
      setTimeout(() => res.end('void 0'), 700);
    } else if (req.url === '/revision.js') {
      res.writeHead(200, { 'Content-Type': 'application/javascript' });
      res.end(`document.title = 'Revision ${++revision}'`);
    } else {
      res.writeHead(200, { 'Content-Type': 'text/html' });
      res.end(req.url === '/next'
        ? '<title>Next</title><script src="/revision.js"></script>'
        : '<title>Loading</title><link rel="modulepreload" href="/revision.js">' +
          '<script src="/slow.js"></script><script src="/ready.js"></script>');
    }
  });
  site.listen(0, '127.0.0.1');
  await once(site, 'listening');
  t.after(() => site.close());
  const url = `http://127.0.0.1:${site.address().port}/`;
  const reader = await createReader({ allowPrivate: true });
  t.after(() => reader.close());
  assert.equal((await reader.read(url, { timeoutMs: 1000 })).title, 'Ready');
  assert.equal(revision, 1);
  assert.equal((await reader.read(url + 'next')).title, 'Revision 2');
});
