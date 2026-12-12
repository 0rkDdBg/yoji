// Renders docs/screenshot.png: the UI with the demo mailbox (src/lib/demo.ts)
// and one message open in the reader.
//
//   npx playwright install chromium    once
//   node scripts/screenshot.mjs
//
// It starts its own Vite dev server, so the UI runs on the mock. The clock,
// time zone and window size are fixed, so the image only changes when the UI
// does.

import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright'
import { createServer } from 'vite'

const root = fileURLToPath(new URL('..', import.meta.url))
const out = fileURLToPath(new URL('../../../docs/screenshot.png', import.meta.url))

/** Waits until a message body frame shows `text`. The reader keeps several
 *  body frames, so there is no single frame to wait on. */
async function bodyShows(page, text) {
  for (let tries = 0; tries < 100; tries++) {
    for (const frame of page.frames().slice(1)) {
      if (await frame.getByText(text).isVisible().catch(() => false)) return
    }
    await page.waitForTimeout(100)
  }
  throw new Error(`no message body shows "${text}"`)
}

const server = await createServer({ root, logLevel: 'warn', server: { port: 18766, strictPort: false } })
await server.listen()
const browser = await chromium.launch()
try {
  const page = await browser.newPage({
    viewport: { width: 1280, height: 800 },
    deviceScaleFactor: 2,
    locale: 'en-US',
    timezoneId: 'UTC',
    colorScheme: 'light',
  })
  await page.clock.setFixedTime(new Date('2026-12-05T21:50:00Z'))
  await page.goto(`${server.resolvedUrls.local[0]}?demo`)
  await page.getByText('Re: Offline sending and the outbox').first().click()
  await bodyShows(page, 'reconnect backoff')
  // Keep the pointer off the list, where it would show the row's buttons.
  await page.mouse.move(960, 600)
  await page.evaluate(() => document.fonts.ready)
  await page.screenshot({ path: out })
  console.log(out)
} finally {
  await browser.close()
  await server.close()
}
