// Load only under the conformance coverage command. Collect V8 counters
// from the actual Chromium page before the unmodified driver closes it.
import assert from 'node:assert/strict'
import { createRequire } from 'node:module'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'

const load = createRequire(new URL('../../../tests/browser/package.json', import.meta.url))
const { chromium } = load('playwright')
const launch = chromium.launch.bind(chromium)
chromium.launch = async (...options) => {
  const browser = await launch(...options)
  const create = browser.newPage.bind(browser)
  const close = browser.close.bind(browser)
  const pages = []
  browser.newPage = async (...settings) => {
    const page = await create(...settings)
    await page.coverage.startJSCoverage({ resetOnNavigation: false, reportAnonymousScripts: true })
    pages.push(page)
    return page
  }
  browser.close = async (...args) => {
    const scripts = []
    for (const page of pages) {
      scripts.push(...await page.coverage.stopJSCoverage())
      const url = new URL(page.url())
      assert.equal(url.hostname, '127.0.0.1')
      const response = await page.request.get(new URL('/unserved', url).href)
      assert.equal(response.status(), 404)
    }
    const file = join(process.env.KEHTO_BROWSER_COUNTERS, 'chromium-' + process.pid + '.json')
    writeFileSync(file, JSON.stringify(scripts))
    return close(...args)
  }
  return browser
}

