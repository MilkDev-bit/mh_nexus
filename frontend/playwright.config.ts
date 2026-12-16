import { defineConfig, devices } from '@playwright/test';

// E2E contra el backend REAL: global-setup crea una base desechable con datos
// ficticios (3 razones sociales), compila y levanta identity-api, y Vite
// sirve la SPA con proxy a esa API. Requiere MH_TEST_ADMIN_URL.
const API_PORT = process.env.E2E_API_PORT ?? '18081';
const WEB_PORT = process.env.E2E_WEB_PORT ?? '5174';

export default defineConfig({
  testDir: './e2e',
  fullyParallel: false,
  workers: 1,
  timeout: 30_000,
  reporter: [['list'], ['html', { open: 'never' }]],
  globalSetup: './e2e/global-setup.ts',
  globalTeardown: './e2e/global-teardown.ts',
  use: {
    baseURL: `http://127.0.0.1:${WEB_PORT}`,
    trace: 'off',
    screenshot: 'only-on-failure',
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
  webServer: {
    command: `npx vite --host 127.0.0.1`,
    url: `http://127.0.0.1:${WEB_PORT}`,
    env: { API_PORT, WEB_PORT },
    reuseExistingServer: false,
    timeout: 60_000,
  },
});
