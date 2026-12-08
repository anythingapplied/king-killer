/**
 * playwright.config.ts - Playwright settings for the browser tests: one worker, since each test boots its own API on :3000.
 *
 * Changes:
 * - 2026-09-09: Created.
 * - 2026-12-08: Header added.
 */
import { defineConfig, devices } from '@playwright/test';

export default defineConfig({
  testDir: './tests',
  // Every test boots its own API on :3000 (see tests/fixtures.ts) - Vite
  // forwards /api to that port (vite.config.ts), so it can't vary per test.
  // One test at a time is the price of each getting a fresh server and
  // database.
  fullyParallel: false,
  workers: 1,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 2 : 0,
  reporter: 'list',
  // The site itself. Reused if one is already running, so a dev server you
  // have open for manual testing is fine.
  webServer: {
    command: 'npm run dev -- --port 5173 --strictPort',
    url: 'http://localhost:5173',
    reuseExistingServer: true,
    timeout: 60_000,
  },
  use: {
    baseURL: 'http://localhost:5173',
    trace: 'on-first-retry',
  },
  projects: [
    {
      name: 'chromium',
      use: {
        ...devices['Desktop Chrome'],
        launchOptions: {
          executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH,
        },
      },
    },
  ],
});
