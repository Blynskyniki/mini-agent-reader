import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';

const read = path => readFileSync(path, 'utf8');
const git = (...args) => execFileSync('git', args, { encoding: 'utf8' }).trim();
const manifest = read('Cargo.toml');
const base = manifest.match(/^version = "(\d+\.\d+\.\d+)"$/m)[1];
const pkg = JSON.parse(read('npm/package.json'));
if (pkg.version !== base) throw Error('Cargo and npm versions must agree');

const version = process.argv[2];
if (!version) {
  // Re-running a commit must not allocate a second version.
  const stable = tags => tags.split('\n').find(t => /^v\d+\.\d+\.\d+$/.test(t));
  const current = stable(git('tag', '--points-at', 'HEAD'));
  const latest = stable(git('tag', '--sort=-version:refname'));
  const [major, minor, patch] = base.split('.').map(Number);
  const [a, b, c] = (latest?.slice(1) || '0.0.0').split('.').map(Number);
  if (!current && (a > major || (a === major && b > minor))) throw Error('Release base is behind the latest series');
  const next = a === major && b === minor ? Math.max(patch, c + 1) : patch;
  console.log(current?.slice(1) || [major, minor, next].join('.'));
} else {
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw Error('Invalid release version');
  // Stamp the ephemeral checkout only. Keep the locked dependency graph.
  writeFileSync('Cargo.toml', manifest.replace(`version = "${base}"`, `version = "${version}"`));
  const lock = read('Cargo.lock').replace(/(\[\[package\]\]\r?\nname = "mar-[^"]+"\r?\nversion = ")[^"]+"/g, `$1${version}"`);
  writeFileSync('Cargo.lock', lock);
  writeFileSync('npm/package.json', JSON.stringify({ ...pkg, version }, null, 2) + '\n');
}
