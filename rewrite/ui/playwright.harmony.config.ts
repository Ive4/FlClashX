import { defineConfig } from '@playwright/test';

import base from './playwright.config';

const url = 'http://127.0.0.1:4180';

export default defineConfig({
  ...base,
  outputDir: './test-results/harmony',
  testIgnore: [],
  testMatch: '**/harmony-ui.spec.ts',
  use: { ...base.use, baseURL: url },
  webServer: {
    command: 'node ../node_modules/vite/bin/vite.js --config vite.config.ts --mode harmony-preview --port 4180',
    url,
    reuseExistingServer: false,
  },
});
