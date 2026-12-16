import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..', '..');

export default async function globalTeardown() {
  const seed = JSON.parse(readFileSync(resolve(here, '.seed.json'), 'utf8')) as { api_pid?: number; database: string };
  if (seed.api_pid) {
    try {
      process.kill(seed.api_pid, 'SIGTERM');
    } catch {
      /* ya terminó */
    }
  }
  await new Promise((r) => setTimeout(r, 500));
  execFileSync(resolve(root, 'target/debug/mh-dev-seed'), ['--drop', seed.database], { cwd: root, stdio: 'inherit' });
}
