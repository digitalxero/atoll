import { chromium } from 'playwright'
import { pathToFileURL } from 'node:url'
import assert from 'node:assert/strict'
import { mkdir, writeFile } from 'node:fs/promises'

import { routes } from './routes.mjs'
const widths = [320, 360, 390, 430, 620, 661, 728, 768, 820, 960, 990, 1105, 1280, 1440, 1920]
const path = pathToFileURL('../index.html').href
const browser = await chromium.launch()
const page = await browser.newPage({ reducedMotion: 'reduce' })
const errors = []
const failures = []
const hints = []
page.on('pageerror', (e) => errors.push(e.message))
await mkdir('.results', { recursive: true })
try {
  await page.goto(path)
  for (const route of routes) {
    await page.evaluate(async (route) => {
      location.hash = '#/' + route
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))
      await document.fonts.ready
    }, route)
    for (const width of widths) {
      await page.setViewportSize({ width, height: 840 })
      const info = await page.evaluate(() => {
        const w = document.documentElement.scrollWidth
        const bad = []
        const warnings = []
        const checks = [
          '.panel',
          '.dialog',
          '.console-top',
          '.web-header',
          '.gallery-item',
          '.hero h1',
          '.preview-caption',
          '.postcard-panel',
          '.btn',
          '.metrics',
          '.switch-label',
          '.reading',
          '.admin-tabs',
          '.customer-line',
          '.admin-nav',
          '.page-heading',
          '.web-actions',
          '.studio-head',
          '.example-row',
          '.primary',
          '.kit-copy',
        ]
        for (const elm of document.querySelectorAll(checks.join(','))) {
          if (elm.closest('.mini') || !elm.clientWidth) continue
          if (elm.scrollWidth > elm.clientWidth + 3) {
            const id = elm.className + ': ' + elm.scrollWidth + '/' + elm.clientWidth
            if (
              elm.matches(
                'button,.panel,.postcard-panel,.reading,.studio-head,.console-top,.admin-tabs,.web-header,.metrics,.gallery-item',
              )
            )
              bad.push(id)
            else warnings.push(id)
          }
        }
        const h = document.querySelector('.hero h1')
        if (h && h.offsetHeight > parseFloat(getComputedStyle(h).lineHeight) * 2.4)
          warnings.push('3-line title')
        if (
          document.querySelector('.gallery-item') &&
          document.querySelector('.preview').clientWidth > innerWidth
        )
          bad.push('oversized thumbnail')
        return { w, bad, warnings }
      })
      if (info.w > width + 1 || info.bad.length) failures.push({ route, width, ...info })
      if (info.warnings.length) hints.push([route, width, info.warnings])
    }
  }
  await writeFile('.results/layout.json', JSON.stringify({ errors, failures, hints }, null, 2))
  console.log(
    routes.length +
      ' routes × ' +
      widths.length +
      ' widths = ' +
      routes.length * widths.length +
      ' layouts. ' +
      failures.length +
      ' failures, ' +
      hints.length +
      ' hints.',
  )
  console.log(failures.slice(0, 12), hints.slice(0, 8))
  assert.equal(errors.length, 0, errors.join('\n'))
  assert.equal(failures.length, 0, 'Layout failures in .results/layout.json')
} finally {
  await browser.close()
}
