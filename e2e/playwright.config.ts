import fs from 'node:fs';
import { defineConfig, devices } from 'playwright/test';
import { webkit } from 'playwright';

// WebKit is only listed when its browser binary is installed, so a Chromium-only
// machine still gets a runnable config instead of a launch failure.
function webkitAvailable(): boolean {
  try {
    return fs.existsSync(webkit.executablePath());
  } catch {
    return false;
  }
}

const outputDir = process.env.E2E_OUTPUT_DIR || '/tmp/rr-e2e/test-results';

export default defineConfig({
  testDir: './specs',
  outputDir,
  fullyParallel: false,
  workers: 1,
  retries: 0,
  timeout: 30_000,
  expect: { timeout: 10_000 },
  forbidOnly: !!process.env.CI,
  reporter: [['list']],
  use: {
    baseURL: process.env.E2E_BASE_URL || 'http://127.0.0.1:20228',
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
    video: 'off',
  },
  projects: [
    { name: 'chromium', use: { ...devices['Desktop Chrome'] } },
    ...(webkitAvailable()
      ? [{ name: 'webkit', use: { ...devices['Desktop Safari'] } }]
      : []),
  ],
});
