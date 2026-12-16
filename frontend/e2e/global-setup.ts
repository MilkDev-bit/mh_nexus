import { execFileSync, spawn } from 'node:child_process';
import { writeFileSync, openSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..', '..');
const E2E_MASTER_KEY = '5e2e5e2e00112233445566778899aabbccddeeff00112233445566778899aabb';
const E2E_AUTH_KEY = 'a11a5e2e00112233445566778899aabbccddeeff00112233445566778899a11a';
export const SEED_FILE = resolve(here, '.seed.json');

async function waitReady(url: string, ms: number) {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    try {
      if ((await fetch(url)).ok) return;
    } catch {
      /* aún no escucha */
    }
    await new Promise((r) => setTimeout(r, 300));
  }
  throw new Error(`identity-api no respondió en ${url}`);
}

export default async function globalSetup() {
  if (!process.env.MH_TEST_ADMIN_URL) throw new Error('Define MH_TEST_ADMIN_URL para correr e2e');
  const port = process.env.E2E_API_PORT ?? '18081';
  execFileSync('cargo', ['build', '-q', '-p', 'identity-api', '-p', 'mh-db', '--features', 'mh-db/test-harness', '--bins'], {
    cwd: root,
    stdio: 'inherit',
  });
  const seed = JSON.parse(
    execFileSync(resolve(root, 'target/debug/mh-dev-seed'), { cwd: root, encoding: 'utf8' }),
  ) as { app_url: string; worker_url: string; database: string };
  const log = openSync(resolve(here, '..', 'test-results-api.log'), 'w');
  const api = spawn(resolve(root, 'target/debug/identity-api'), [], {
    cwd: root,
    env: {
      ...process.env,
      DATABASE_URL: seed.app_url,
      PORT: port,
      RUST_LOG: 'warn',
      // Llave maestra SOLO de prueba (ficticia); en Railway va como variable secreta.
      MH_CONNECTOR_MASTER_KEY: E2E_MASTER_KEY,
      // Timbrado simulado: sin CSD ni PAC; cada CFDI queda marcado sin validez fiscal.
      MH_PAC_MODE: 'simulado',
      // Llave del secreto TOTP SOLO de prueba (ficticia).
      MH_AUTH_MASTER_KEY: E2E_AUTH_KEY,
      // Asistente: sin Redis ni llaves de IA (todo simulado y anunciado);
      // indexación en línea con el rol worker de la base de prueba.
      RAG_INLINE_WORKER_DATABASE_URL: seed.worker_url,
    },
    stdio: ['ignore', log, log],
    detached: true,
  });
  api.unref();
  writeFileSync(SEED_FILE, JSON.stringify({ ...seed, api_pid: api.pid }, null, 2));
  await waitReady(`http://127.0.0.1:${port}/readyz`, 30_000);
}
