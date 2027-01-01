import { chromium, firefox, webkit } from 'playwright'
import { createRequire } from 'node:module'
import { access, readdir, mkdir, writeFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'
import { join } from 'node:path'
import { verifyAnalytics } from './analytics.mjs'

const draft = process.argv.includes('--draft')
const engine = process.env.ENGINE || 'chromium'
const root = new URL('../../public/', import.meta.url)
const origin = process.env.ATOLL_PAGES || 'https://atoll.test/atoll/'
assert.ok(origin.endsWith('/'))
const output = fileURLToPath(new URL('../.results/', import.meta.url))
await mkdir(output, { recursive: true })
const browser = await { chromium, firefox, webkit }[engine].launch(
  engine === 'chromium' && process.env.CHROME_PATH ? { executablePath: process.env.CHROME_PATH } : {},
)
const context = await browser.newContext({
  viewport: { width: 1380, height: 940 },
  reducedMotion: 'reduce',
})
// Live UI checks must not generate real analytics traffic. Tracking behavior
// is covered separately by verifyAnalytics with intercepted requests.
if (process.env.ATOLL_PAGES)
  await context.addInitScript(() => Object.defineProperty(navigator, 'doNotTrack', { value: '1' }))
await context.addInitScript({ path: createRequire(import.meta.url).resolve('axe-core/axe.min.js') })
if (!process.env.ATOLL_PAGES)
  await context.route('**/*', async (route) => {
    const path = route.request().url()
    if (!path.startsWith(origin)) return route.abort()
    const local = new URL(path.slice(origin.length).split('#')[0], root)
    if (!local.href.startsWith(root.href)) return route.abort()
    await route.fulfill({ path: fileURLToPath(local) })
  })
const page = await context.newPage()
page.setDefaultTimeout(5000)
const issues = []
let audits = 0,
  layouts = 0,
  links = 0
const commands = []
page.on('pageerror', (e) => issues.push(e.message))
page.on('request', (r) => {
  if (!r.url().startsWith(origin) && !r.url().startsWith('data:'))
    issues.push('Unexpected request ' + r.url())
})
page.on('response', (r) => {
  if (r.status() >= 400) issues.push([r.status(), r.url()])
})
page.on('requestfailed', (r) =>
  issues.push(['Failed request', r.url(), r.resourceType(), r.failure()?.errorText]),
)
const by = (role, name) => page.getByRole(role, { name, exact: true })
const button = (name) => by('button', name).click()
const see = (name) => page.getByText(name, { exact: true }).first().waitFor()
async function audit(view) {
  const violations = await page.evaluate(async () => {
    const result = await window.axe.run(document, {
      runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'] },
    })
    return result.violations.map((v) => ({
      id: v.id,
      nodes: v.nodes.slice(0, 3).map((n) => n.target),
      message: v.nodes[0].failureSummary,
    }))
  })
  if (violations.length) issues.push({ view, violations })
  audits++
}
async function layout(view) {
  for (const width of [320, 365, 390, 520, 600, 701, 768, 800, 810, 950, 1024, 1200, 1380]) {
    await page.setViewportSize({ width, height: 900 })
    const size = await page.evaluate(() => document.documentElement.scrollWidth)
    if (size > width + 1) issues.push([view, width, size])
    layouts++
  }
}
async function checkLinks() {
  const refs = await page.evaluate(() =>
    Array.from(
      document.querySelectorAll('a[href],script[src],link[href],img[src]'),
      (e) => e.href || e.src,
    ),
  )
  for (const href of refs) {
    assert.ok(href.startsWith(origin) || href.startsWith('https://') || href.startsWith('mailto:'), href)
    if (!href.startsWith(origin)) continue
    const target = new URL(href)
    const file = target.pathname.slice(new URL(origin).pathname.length)
    if (!draft) await access(new URL(file, root))
    if (target.hash && file === 'index.html')
      assert.ok((await page.locator(target.hash).count()) || !page.url().endsWith('/index.html'), href)
    links++
  }
}
const capture = (name) => page.screenshot({ path: join(output, engine + '-site-' + name + '.png') })
try {
  await page.goto(origin + 'index.html')
  await page.evaluate(() => document.fonts.ready)
  await checkLinks()
  await capture('landing')
  await audit('landing')
  await layout('landing')
  await page.setViewportSize({ width: 375, height: 829 })
  await capture('phone')
  await button('Menu')
  await by('link', 'Docs').waitFor()
  await page.keyboard.press('Escape')
  assert.equal(await by('button', 'Menu').getAttribute('aria-expanded'), 'false')
  await page.setViewportSize({ width: 1380, height: 940 })
  await by('link', 'Try a placement rule').click()
  for (const [provider, city] of [
    ['aws', 'Oregon'],
    ['azure', 'Tokyo'],
    ['gcp', 'Frankfurt'],
    ['none', 'Tokyo'],
  ]) {
    await page.getByLabel('Excluded provider').selectOption(provider)
    await button('Check client view in ' + city)
    assert.equal(await page.locator('#grid td').count(), provider === 'none' ? 9 : 0)
    await audit('query ' + provider)
    await page.keyboard.press('Escape')
  }
  await page.getByLabel('Excluded provider').selectOption('aws')
  await button('Customer coral')
  await button('Check client view in Oregon')
  assert.equal(await page.locator('#grid td').count(), 6)
  await button('Close query')
  await button('Customer x')
  await button('Show configuration')
  assert.match(await page.locator('#toml').textContent(), /providers = \["aws"\]/)
  await layout('configuration')
  for (const language of ['Go', 'Python', 'Rust', 'TypeScript']) {
    await button(language)
    assert.match(await page.locator('#library').innerText(), new RegExp(language))
    const text = await page.locator('#snippet').textContent()
    assert.ok(text.includes('orders') && !commands.includes(text))
    commands.push(text)
  }
  const files = (await readdir(new URL('docs/', root))).filter((f) => f.endsWith('.html'))
  if (!draft) assert.equal(files.length, 12)
  for (const file of files) {
    await page.goto(origin + 'docs/' + file)
    await page.evaluate(() => document.fonts.ready)
    assert.equal(await page.locator('main h1').count(), 1)
    if (file === 'performance.html') {
      const chart = page.locator('figure.measurements')
      const rows = chart.locator('details')
      assert.equal(await rows.count(), 4)
      const bars = await chart
        .locator('.pace')
        .evaluateAll((xs) => xs.map((x) => Number.parseFloat(x.getAttribute('width'))))
      assert.ok(bars.length === 4 && bars.every((w) => w > 0 && w <= 100))
      assert.equal(await chart.locator('a[href$=".json"]').count(), 8)
      await chart.scrollIntoViewIfNeeded()
      await capture('measurements')
      for (const [index, runs] of [3, 3, 1, 1].entries()) {
        const row = rows.nth(index)
        const summary = row.locator('summary')
        assert.equal(await row.locator('li:visible').count(), 0)
        await summary.focus()
        await page.keyboard.press('Enter')
        assert.equal(await row.locator('li:visible').count(), runs)
        assert.match(await row.innerText(), /p50 .*p95 .*p99 .* ms/)
      }
      await page.setViewportSize({ width: 375, height: 829 })
      await chart.locator('summary').first().scrollIntoViewIfNeeded()
      await capture('measurements-phone')
    }
    await checkLinks()
    await audit(file)
    await layout(file)
  }
  await page.goto(origin + 'demo/index.html')
  await see('Where do these orders live?')
  await see('No access')
  await layout('demo')
  await audit('demo')
  await capture('demo')
  const route = async (name) => {
    await by('link', name).click()
    await page.locator('main h1').waitFor()
  }
  await button('Browse rows')
  await see('Helsinki')
  await page.getByLabel('Demo peer').selectOption('1')
  await see('Vancouver')
  assert.equal(await page.getByText('Helsinki', { exact: true }).count(), 0)
  await page.getByLabel('Demo peer').selectOption('3')
  await see('Helsinki')
  await button('Insert row')
  await page
    .getByLabel('Row JSON')
    .fill(JSON.stringify({ customer_id: 'x', id: '1209', status: 'demo-order' }))
  await button('Review insert')
  await button('Confirm insert')
  await see('demo-order')
  await route('SQL editor')
  await page.getByLabel('SQL statement').fill("select * from orders where customer_id='x'")
  await button('Run SQL')
  await see('demo-order')
  await route('Changes')
  await page.getByLabel('Subscription key').selectOption('customer_id')
  await page.getByLabel('Subscription value').fill('coral')
  await button('Start stream')
  await see('Live')
  await button('Pause')
  await button('Send order')
  await button('Resume')
  await see('change')
  await audit('change')
  await route('Recovery')
  await button('Calculate checksums')
  await see('Copy checksum report')
  await page.getByLabel('Comparison report').fill('invalid')
  await see('Paste a complete checksum report.')
  await layout('checksums')
  await audit('checksums')
  await button('Create backup')
  await button('Confirm backup')
  await see('Backup created')
  await button('Send order')
  await button('Restore demo backup')
  await see('Sample rows restored')
  await page.getByLabel('Demo role').selectOption('reader')
  assert.ok(await by('button', 'Create backup').isDisabled())
  assert.ok(await by('button', 'Calculate checksums').isDisabled())
  await button('Reset demo')
  await see('Where do these orders live?')
  await button('Browse rows')
  await see('Vancouver')
  assert.equal(await page.getByText('demo-order', { exact: true }).count(), 0)
  assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0)
  await button('Sign out')
  await page.locator('main .hero').waitFor()
  await writeFile(join(output, engine + '-site-audits.json'), JSON.stringify(issues, null, 2))
  assert.deepEqual(issues, [])
  await verifyAnalytics(browser)
  console.log(
    engine +
      ' passed placement, four clients, mobile navigation, demo write, stream resume, SQL and backup, ' +
      links +
      ' local references, ' +
      audits +
      ' audits and ' +
      layouts +
      ' layouts',
  )
} catch (error) {
  await capture('error')
  await writeFile(join(output, engine + '-site-error.json'), JSON.stringify(issues, null, 2))
  throw error
} finally {
  await browser.close()
}
