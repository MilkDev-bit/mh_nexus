import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// En desarrollo, /api se envía a identity-api. En Railway, el frontend
// estático usa VITE_API_BASE_URL apuntando al dominio público de identity-api.
const apiPort = process.env.API_PORT ?? '8080';

export default defineConfig({
  plugins: [react()],
  server: {
    port: Number(process.env.WEB_PORT ?? 5173),
    strictPort: true,
    proxy: { '/api': { target: `http://127.0.0.1:${apiPort}`, ws: true } },
  },
  build: { sourcemap: true },
});
