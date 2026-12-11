// Copies the viewer page from the Android app into the desktop app, so both always show the same page.
// The desktop-only files (desktop.js, desktop.css) live next to the copies and are not touched.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const desktop = join(dirname(fileURLToPath(import.meta.url)), '..');
const android = join(desktop, '..', 'app', 'src', 'main');
const target = join(desktop, 'ui', 'viewer');

const files = [
  [join(android, 'assets', 'web', 'index.html'), 'index.html'],
  [join(android, 'assets', 'web', 'app.js'), 'app.js'],
  [join(android, 'assets', 'web', 'app.css'), 'app.css'],
  [join(android, 'assets', 'web', 'icon.svg'), 'icon.svg'],
  [join(android, 'res', 'font', 'geist.ttf'), 'geist.ttf'],
];

// Written only when changed, and as new files: a copy keeps the source's old modified time, which Cargo
// would take to mean the page hadn't changed since the last build.
mkdirSync(target, { recursive: true });
let changed = 0;
for (const [from, name] of files) {
  const to = join(target, name);
  const content = readFileSync(from);
  if (existsSync(to) && readFileSync(to).equals(content)) continue;
  writeFileSync(to, content);
  changed++;
}
console.log(changed ? `Viewer updated in ${target} (${changed} changed)` : 'Viewer is up to date');
