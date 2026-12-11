// Builds Lumen Setup: the desktop app first, then the setup program that carries it.
// The result is Lumen-Setup-<version>.exe in the release folder of the Cargo target folder.
import { spawnSync } from 'node:child_process';
import { copyFileSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const desktop = join(dirname(fileURLToPath(import.meta.url)), '..');
const installer = join(desktop, 'installer');
const android = join(desktop, '..', 'app', 'src', 'main');
const { version } = JSON.parse(readFileSync(join(desktop, 'src-tauri', 'tauri.conf.json'), 'utf8'));
// Both programs share one target folder, so the setup reuses the app's compiled libraries.
const target = process.env.CARGO_TARGET_DIR || join(desktop, 'src-tauri', 'target');
const release = join(target, 'release');

function step(command, args, options = {}) {
  const result = spawnSync(command, args, { stdio: 'inherit', ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

step(process.execPath, [join(desktop, 'node_modules', '@tauri-apps', 'cli', 'tauri.js'), 'build', '--ci'], {
  cwd: desktop,
  env: { ...process.env, CARGO_TARGET_DIR: target },
});

copyFileSync(join(android, 'res', 'font', 'geist.ttf'), join(installer, 'ui', 'geist.ttf'));
copyFileSync(join(android, 'assets', 'web', 'icon.svg'), join(installer, 'ui', 'icon.svg'));

step('cargo', ['build', '--release', '--manifest-path', join(installer, 'Cargo.toml')], {
  env: { ...process.env, CARGO_TARGET_DIR: target, LUMEN_APP_EXE: join(release, 'lumen-desktop.exe') },
});

const output = join(release, `Lumen-Setup-${version}.exe`);
copyFileSync(join(release, 'lumen-setup.exe'), output);
console.log(`Lumen Setup: ${output}`);
