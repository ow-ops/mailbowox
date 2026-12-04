// Writes src/licenses.json, the open-source licences of what the app ships, for Settings. Run after changing
// dependencies: `pnpm licenses:update`. With --check, only tells whether the lockfiles changed since.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const root = new URL('../../..', import.meta.url).pathname;
const app = new URL('..', import.meta.url).pathname;
const output = join(app, 'src/licenses.json');

const hash = createHash('sha256');
for (const lockfile of ['Cargo.lock', 'apps/desktop/src-tauri/Cargo.lock', 'pnpm-lock.yaml']) {
  hash.update(readFileSync(join(root, lockfile)));
}
const lockfiles = hash.digest('hex');

if (process.argv.includes('--check')) {
  if (JSON.parse(readFileSync(output, 'utf8')).lockfiles !== lockfiles) {
    console.error('Dependencies changed since src/licenses.json was written: run `pnpm licenses:update` in apps/app.');
    process.exit(1);
  }
  process.exit(0);
}

const run = (command, args, cwd) =>
  execFileSync(command, args, { cwd, encoding: 'utf8', maxBuffer: 1 << 28, env: { ...process.env, CI: '1' } });

// Some packages keep theirs in a LICENSES folder.
const licenseText = (dir) =>
  readdirSync(dir, { withFileTypes: true })
    .filter((entry) => /^(licen[cs]e|copying|notice)/i.test(entry.name))
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((entry) =>
      entry.isDirectory() ? licenseText(join(dir, entry.name)) : readFileSync(join(dir, entry.name), 'utf8').trim(),
    )
    .join('\n\n');

// The desktop app builds on the core, and the web app runs the SQL worker beside it. Build and dev
// dependencies don't ship.
function crates() {
  const found = new Map();
  for (const manifest of ['apps/desktop/src-tauri/Cargo.toml', 'crates/sql-worker/Cargo.toml']) {
    const metadata = JSON.parse(
      run('cargo', ['metadata', '--format-version', '1', '--locked', '--manifest-path', manifest], root),
    );
    const packages = new Map(metadata.packages.map((p) => [p.id, p]));
    const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
    const pending = [metadata.resolve.root];
    const seen = new Set(pending);
    while (pending.length) {
      for (const dep of nodes.get(pending.pop()).deps) {
        if (seen.has(dep.pkg) || !dep.dep_kinds.some((kind) => kind.kind === null)) continue;
        seen.add(dep.pkg);
        pending.push(dep.pkg);
      }
    }
    for (const id of seen) {
      const p = packages.get(id);
      if (!p.source) continue;
      found.set(`${p.name}@${p.version}`, {
        name: p.name,
        version: p.version,
        license: p.license ?? '',
        text: licenseText(p.manifest_path.replace(/\/Cargo\.toml$/, '')),
      });
    }
  }
  return [...found.values()];
}

// The packages Metro bundles for any platform, read from the source maps of an export.
function npmPackages() {
  const out = mkdtempSync(join(tmpdir(), 'licenses-'));
  try {
    run('npx', ['expo', 'export', '--platform', 'all', '--source-maps', '--no-bytecode', '--output-dir', out], app);
    const dirs = new Set();
    const collect = (map) => {
      for (const source of map.sources ?? []) {
        const match = /^(.*\/node_modules\/(?:@[^/]+\/)?[^/]+)\//.exec(source);
        if (match) dirs.add(join(root, match[1]));
      }
      for (const section of map.sections ?? []) collect(section.map);
    };
    for (const file of readdirSync(out, { recursive: true })) {
      if (file.endsWith('.map')) collect(JSON.parse(readFileSync(join(out, file), 'utf8')));
    }
    return [...dirs].map((dir) => {
      const manifest = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
      const license = manifest.license?.type ?? manifest.license ?? '';
      return { name: manifest.name, version: manifest.version, license, text: licenseText(dir) };
    });
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}

const vendored = [
  {
    name: 'MailTrackerBlocker (tracker list)',
    version: '7463682',
    license: 'BSD-3-Clause',
    text: readFileSync(join(root, 'crates/core/data/trackers-LICENSE'), 'utf8').trim(),
  },
];

// Many packages carry the same text, so each is kept once.
const texts = [];
const textIndex = new Map();
// pnpm keeps one directory per set of peers, so a package can turn up more than once.
const unique = new Map([...crates(), ...npmPackages(), ...vendored].map((item) => [`${item.name}@${item.version}`, item]));
const packages = [...unique.values()]
  .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version))
  .map(({ text, ...rest }) => {
    if (!text) return { ...rest, text: null };
    if (!textIndex.has(text)) textIndex.set(text, texts.push(text) - 1);
    return { ...rest, text: textIndex.get(text) };
  });

writeFileSync(output, `${JSON.stringify({ lockfiles, packages, texts })}\n`);
console.log(`${packages.length} packages, ${texts.length} texts`);
