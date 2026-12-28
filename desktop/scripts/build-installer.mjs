// Builds Lumen Setup: the Start menu panel, the desktop app that carries it, and the setup program that carries both.
// The result is Lumen-Setup-<version>.exe in the release folder of the Cargo target folder.
import { spawnSync } from 'node:child_process';
import { copyFileSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const desktop = join(dirname(fileURLToPath(import.meta.url)), '..');
const manifest = readFileSync(join(desktop, 'app', 'Cargo.toml'), 'utf8');
const version = manifest.match(/^version = "([^"]+)"/m)[1];
const target = process.env.CARGO_TARGET_DIR || join(desktop, '..', 'target');
const release = join(target, 'release');

function step(args) {
  const result = spawnSync('cargo', args, { cwd: desktop, stdio: 'inherit', env: { ...process.env, CARGO_TARGET_DIR: target } });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

const panel = spawnSync(process.execPath, [join(desktop, 'scripts', 'build-start.mjs')], { stdio: 'inherit' });
if (panel.status !== 0) process.exit(panel.status ?? 1);
const locked = process.env.CI ? ['--locked'] : [];
step(['build', '--release', ...locked, '-p', 'lumen-desktop']);
step(['build', '--release', ...locked, '-p', 'lumen-setup']);

const output = join(release, `Lumen-Setup-${version}.exe`);
copyFileSync(join(release, 'lumen-setup.exe'), output);
console.log(`PhoneDeskSync Setup: ${output}`);
