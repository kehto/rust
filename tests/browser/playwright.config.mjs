import { defineConfig } from '@playwright/test';

export default defineConfig({
  globalSetup: './lib/build.mjs',
  testDir: './specs',
  outputDir: process.env.KEHTO_BROWSER_RESULTS ?? 'test-results',
  forbidOnly: Boolean(process.env.CI),
  workers: 1,
  reporter: 'list',
  use: {
    serviceWorkers: 'block',
    trace: 'retain-on-failure',
  },
  projects: ['chromium', 'firefox', 'webkit'].map(browserName => ({
    name: browserName,
    use: { browserName },
  })),
});
