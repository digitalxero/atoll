import { chromium } from 'playwright'
import { pathToFileURL } from 'node:url'
import { mkdir, writeFile } from 'node:fs/promises'
import { AxeBuilder } from '@axe-core/playwright'
import { atollRoutes, brands, routes } from './routes.mjs'
await mkdir('.results', { recursive: true })
const browser = await chromium.launch()
try {
  const context = await browser.newContext({
    reducedMotion: 'reduce',
    viewport: { width: 1380, height: 900 },
  })
  const page = await context.newPage()
  const data = {}
  async function check(route) {
    await page.evaluate(async () => {
      await document.fonts.ready
    })
    const result = await new AxeBuilder({ page })
      .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
      .analyze()
    for (const v of result.violations) {
      for (const node of v.nodes) {
        const key = v.id + ' ' + node.target
        if (!data[key])
          data[key] = { message: node.failureSummary, routes: [], html: node.html.slice(0, 160) }
        data[key].routes.push(route)
      }
    }
  }
  const goto = async (route) => {
    await page.goto(pathToFileURL('../index.html').href + '#/' + route)
    await page.evaluate(async () => {
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))
    })
  }
  for (const route of routes) {
    await goto(route)
    await check(route)
  }
  for (const [route, action] of [
    ['admin', 'Edit rule'],
    ['lagoon/console', 'Add peer'],
    ['signal/console', 'Send a write'],
    ['meridian/console', 'Edit rule'],
    ['reef/console', 'Connect'],
    ['studio/site', 'My picks'],
  ]) {
    await goto(route)
    await page.getByRole('button', { name: action, exact: true }).click()
    await check(route + ' ' + action)
    await page.keyboard.press('Escape')
  }
  await page.setViewportSize({ width: 390, height: 844 })
  for (const route of atollRoutes) {
    await goto(route)
    await check(route + ' mobile')
  }
  for (const brand of brands) {
    for (const view of ['site', 'console', 'console/rules', 'console/stream']) {
      const route = brand + '/' + view
      await goto(route)
      await check(route + ' mobile')
    }
  }
  await writeFile('.results/access.json', JSON.stringify(data, null, 2))
  console.log(Object.keys(data).length, 'unique violations. See .results/access.json.')
  console.log(Object.keys(data).slice(0, 16))
  if (Object.keys(data).length) process.exitCode = 1
} finally {
  await browser.close()
}
