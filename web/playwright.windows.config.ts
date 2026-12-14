import { defineConfig } from '@playwright/test';

// Windows end-to-end test against the service the MSI installed (real capture, input and
// session-user processes in the logged-in desktop session). Run on a Windows PC or CI runner
// after installing the MSI: `npx playwright test -c playwright.windows.config.ts`.
export default defineConfig({
  testDir: './e2e-windows',
  timeout: 60_000,
  expect: { timeout: 15_000 },
  workers: 1,
  reporter: [['list'], ['html', { open: 'never', outputFolder: 'playwright-report-windows' }]],
  outputDir: 'test-results-windows',
  globalSetup: './e2e-windows/setup.ts',
  use: {
    baseURL: process.env.LSERVICE_URL ?? 'http://127.0.0.1:7820',
    storageState: 'e2e-windows/.state.json',
    viewport: { width: 1280, height: 800 },
    // Google Chrome decodes H.264; Playwright's own Chromium may not.
    launchOptions: { channel: process.env.PW_CHANNEL ?? 'chrome' },
    screenshot: 'on',
    trace: 'retain-on-failure',
    permissions: ['clipboard-read', 'clipboard-write'],
  },
});
