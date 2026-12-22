import { defineConfig } from '@playwright/test'

const port = 45489
const url = 'http://127.0.0.1:' + port + '/rust/'

export default defineConfig({
  testDir: '.',
  outputDir: '../test-results/manual',
  forbidOnly: Boolean(process.env.CI),
  workers: 1,
  reporter: 'list',
  webServer: {
    command: 'npm --prefix ../../../docs run preview -- --host 127.0.0.1 --port ' + port + ' --strictPort',
    url,
    timeout: 30_000,
  },
  use: { baseURL: url, trace: 'retain-on-failure' },
  projects: ['chromium', 'firefox', 'webkit'].map(browserName => ({
    name: browserName, use: { browserName },
  })),
})
