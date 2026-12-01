import { defineConfig } from '@playwright/test';
import { existsSync } from 'node:fs';
import { join } from 'node:path';

const server = 'http://127.0.0.1:4179';
const externalServer = process.env.FLCLASH_E2E_BASE_URL;
const windowsChrome = process.platform === 'win32' && process.env.ProgramFiles
  ? join(process.env.ProgramFiles, 'Google', 'Chrome', 'Application', 'chrome.exe')
  : undefined;
const executablePath = process.env.FLCLASH_CHROME_PATH
  ?? (windowsChrome && existsSync(windowsChrome) ? windowsChrome : undefined);

export default defineConfig({
  testDir: './e2e',
  testIgnore: '**/harmony-ui.spec.ts',
  outputDir: './test-results',
  expect: { timeout: 3_000 },
  reporter: 'list',
  use: {
    baseURL: externalServer ?? server,
    browserName: 'chromium',
    ...(executablePath ? { launchOptions: { executablePath } } : {}),
    trace: 'retain-on-failure',
  },
  ...(externalServer ? {} : {
    webServer: {
      command: 'node ../node_modules/vite/bin/vite.js --mode e2e --port 4179',
      url: server,
      reuseExistingServer: false,
    },
  }),
});
