import { defineConfig } from 'vite';

export default defineConfig({
  // Relative addresses, so that the built page works in any folder of any host.
  base: './',
  worker: { format: 'es' },
  build: { target: 'es2023', assetsInlineLimit: 0 },
});
