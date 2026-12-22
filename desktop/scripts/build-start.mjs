// Builds the module that shows the phone in the Start menu. The app's build packs it in, so this comes first.
import { spawnSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const desktop = join(dirname(fileURLToPath(import.meta.url)), '..');
const target = process.env.CARGO_TARGET_DIR || join(desktop, '..', 'target');
const locked = process.env.CI ? ['--locked'] : [];
// The C runtime goes into the module: Start cannot be counted on to have one.
const args = ['rustc', '--profile', 'start', ...locked, '-p', 'lumen-start', '--', '-C', 'target-feature=+crt-static'];
const result = spawnSync('cargo', args, { cwd: desktop, stdio: 'inherit', env: { ...process.env, CARGO_TARGET_DIR: target } });
if (result.error) throw result.error;
process.exit(result.status ?? 1);
