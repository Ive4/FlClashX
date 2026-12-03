import { fileURLToPath } from 'node:url';
import react from '@vitejs/plugin-react';
import tailwind from '@tailwindcss/vite';
import { defineConfig } from 'vite';

export default defineConfig(({ command, mode }) => ({
  root: fileURLToPath(new URL('.', import.meta.url)),
  plugins: [
    react(),
    tailwind(),
    ...(command === 'serve' && mode === 'harmony-preview' ? [{
      name: 'flclash-harmony-preview',
      transformIndexHtml: (html: string) => html.replace('/src/main.tsx', '/src/harmony-preview.tsx'),
    }] : []),
    ...(command === 'serve' && mode === 'e2e' ? [{
      name: 'flclash-e2e-entry',
      transformIndexHtml(html: string, context: { originalUrl?: string }) {
        const url = new URL(context.originalUrl ?? '/', 'http://127.0.0.1');
        return url.searchParams.has('fixture')
          ? html.replace('/src/main.tsx', '/e2e/fixture-entry.tsx')
          : html;
      },
    }] : []),
  ],
  server: {
    host: '127.0.0.1',
    port: 1420,
    strictPort: true,
  },
  optimizeDeps: { include: ['yaml'] },
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.endsWith('/api/generated.validators.js')) return 'contract-validators';
          if (/\/node_modules\/(react|react-dom|scheduler|react-router)\//.test(id)) return 'react-vendor';
        },
      },
    },
  },
}));
