import { chromium, firefox, webkit } from 'playwright'
import assert from 'node:assert/strict'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { pathToFileURL } from 'node:url'
const brands = ['lagoon', 'signal', 'reef', 'meridian']
const names = ['Lagoon', 'Signal', 'Reef', 'Meridian']
const engine = process.env.ENGINE || 'chromium'
const browser = await { chromium, firefox, webkit }[engine].launch()
const errors = [],
  external = []
const reports = []
await mkdir('.results', { recursive: true })
const context = await browser.newContext({
  viewport: { width: 1420, height: 935 },
  acceptDownloads: true,
  reducedMotion: 'reduce',
})
await context.setOffline(true)
const page = await context.newPage()
page.setDefaultTimeout(12000)
page.on('pageerror', (e) => errors.push(e.message))
page.on('request', (r) => {
  if (/^https?:/.test(r.url())) external.push(r.url())
})
page.on('console', (msg) => {
  if (msg.type() === 'error') errors.push(msg.text())
})
const dialog = page.getByRole('dialog')
const btn = (name, root = page) => root.getByRole('button', { name, exact: true })
const click = (name, root) => btn(name, root).click()
const field = (name, root = page) => root.getByLabel(name, { exact: true })
const select = (label, id, root = page) => field(label, root).selectOption(id)
const see = async (target, part) =>
  assert.ok(
    (await target.innerText()).includes(part),
    'Expected ' + JSON.stringify(part) + ' in ' + (await target.innerText()).slice(0, 380),
  )
const heading = (title) =>
  page.getByRole('heading', { name: title, exact: true }).first().waitFor({ state: 'visible' })
const open = async (route = '', file = '../index.html') => {
  await page.goto(pathToFileURL(file).href + '#/' + route)
  await page.evaluate(async () => {
    await document.fonts.ready
  })
}
const root = () => page.locator('.console-page')
const snapshot = async (name) => page.screenshot({ path: '.results/' + name + '.png' })
const menu = async (name) => {
  if (await btn('Open console navigation').isVisible()) await click('Open console navigation')
  await click(name, page.locator('nav:visible').filter({ has: page.locator('.nav-item') }))
}
async function step(name, fn) {
  try {
    await fn()
    assert.equal(errors.length, 0, errors.join('\n'))
    reports.push(name)
    console.log('PASS', name)
  } catch (e) {
    console.error('FAIL', name, page.url())
    await snapshot('failed-browser-' + engine)
    console.error((await page.locator('body').innerText()).slice(0, 1100))
    throw e
  }
}
async function downloadFrom(button, root = page) {
  const download = page.waitForEvent('download')
  await click(button, root)
  const file = await download
  const path = await file.path()
  const text = await readFile(path, 'utf8')
  return { name: file.suggestedFilename(), text }
}
try {
  await step(
    'The default Atoll website, admin and brand kit use Reef without studio controls',
    async () => {
      await page.goto(pathToFileURL('../index.html').href)
      await page.locator('.atoll .reef-hero').waitFor()
      assert.equal(await page.locator('.studio-head, .gallery').count(), 0)
      assert.equal(await page.title(), 'Atoll · A home for every row.')
      const icon = await page.locator('link[rel=icon]').getAttribute('href')
      const mark = (await readFile('../design/marks/reef.svg', 'utf8')).trim()
      assert.equal(decodeURIComponent(icon.split(',')[1]), mark)
      await click('Visit the console')
      await heading('Where do these orders live?')
      assert.equal(new URL(page.url()).hash, '#/admin')
      await see(page.locator('.postcard-panel').first(), 'No access')
      await see(page.locator('.postcard-panel').nth(1), '3 visible orders')
      await menu('Residency')
      await heading('Residency')
      assert.equal(new URL(page.url()).hash, '#/admin/rules')
      await page.reload()
      await page.locator('.atoll .reef .matrix').waitFor()
      await click('Reset demo', page.locator('.console-top'))
      assert.doesNotMatch(await dialog.innerText(), /four consoles|design picks/)
      await click('Cancel', dialog)
      await click('Website', page.locator('.console-top'))
      await click('Brand kit')
      await heading('Atoll brand kit')
      assert.equal(new URL(page.url()).hash, '#/brand')
      const asset = await downloadFrom('Download mark')
      assert.equal(asset.text.trim(), mark)
      await click('Admin console')
      await page.locator('.atoll .reef .dashboard').waitFor()
      await page.goBack()
      await heading('Atoll brand kit')
      await click('Website')
      await page.locator('.reef-hero').waitFor()
      assert.equal(await page.evaluate(() => localStorage.getItem('atoll-studio-favorites-1')), null)
    },
  )
  await step('Offline gallery has three surfaces and four live previews', async () => {
    await open('studio/site')
    for (const v of ['Website', 'Admin', 'Brand', 'Website']) {
      await click(v)
      assert.equal(await page.locator('.gallery-item').count(), 4)
      assert.equal(await page.locator('.preview [inert]').count(), 4)
    }
    assert.equal(
      await page
        .locator('.gallery-item img')
        .evaluateAll((imgs) => imgs.filter((i) => !i.naturalWidth).length),
      0,
    )
  })
  for (const [i, id] of brands.entries()) {
    const name = names[i]
    await step(name + ' website, navigation and independent example', async () => {
      await click('Explore ' + name + ' website')
      await page.locator('.' + id + ' .hero').waitFor()
      if (id === 'lagoon') {
        await click('Trace a write from Azure Tokyo')
        await see(page.locator('.trace-receipt'), 'Tokyo wrote')
        await click('Clear trace')
      } else if (id === 'signal') {
        await click('Send a sample write')
        await see(page.locator('.sample-packet'), '4802')
        await see(page.locator('.sample-packet'), 'Delivered')
      } else if (id === 'reef') {
        await click('Try a placement rule')
        assert.ok(
          await page
            .locator('.placement-lab')
            .evaluate((el) => el.getBoundingClientRect().top < innerHeight),
        )
      } else {
        await click('Next principle')
        await see(page.locator('.hero h1'), 'Every peer')
        await click('Live clients')
        await see(page.locator('.hero h1'), 'From commit')
        await click('Previous principle')
        await click('Residency')
      }
      await select('Exclude a cloud for x', 'Azure')
      await see(page.locator('.lab-peers>div').last(), 'No access')
      await select('View customer', 'mira')
      assert.equal(await page.locator('.lab-peers .excluded').count(), 0)
      await click(id === 'meridian' ? 'Architecture' : 'How it works', page.locator('.web-header'))
      await heading('A ring of active peers.')
      await click(id === 'signal' ? 'Client SDKs' : 'Developers', page.locator('.web-header'))
      await heading('From database to app.')
      for (const lang of ['Go', 'Python', 'Rust', 'PostgreSQL', 'TypeScript']) {
        await click(lang)
        assert.equal(await btn(lang).getAttribute('aria-pressed'), 'true')
        assert.ok((await page.locator('.editor code').innerText()).length > 35)
      }
      await click('Enterprise', page.locator('.web-header'))
      await heading('Operations with boundaries.')
      await page.locator('summary').nth(2).click()
      await click('Try a snapshot')
      await heading('Recovery')
      await menu('Peers')
      await heading('Peers')
      await click('Website', page.locator('.studio-head'))
      await click('Open console', page.locator('.web-header'))
      await page.locator('.' + id + ' .dashboard').waitFor()
    })
    await step(name + ' brand kit, SVG and focus mode', async () => {
      await click('Brand')
      await heading(name)
      await click('Cycle background')
      await page.locator('.specimen.color-1').waitFor()
      const result = await downloadFrom('Download mark')
      assert.equal(result.name, 'atoll-' + id + '.svg')
      assert.equal(result.text.trim(), (await readFile('../design/marks/' + id + '.svg', 'utf8')).trim())
      const logo = await downloadFrom('Download logo')
      assert.equal(logo.name, 'atoll-' + id + '-logo.svg')
      const svg = await page.evaluate((text) => {
        const doc = new DOMParser().parseFromString(text, 'image/svg+xml')
        return [
          doc.querySelectorAll('parsererror').length,
          doc.querySelectorAll('[data-part="word"] path').length,
          doc.querySelectorAll('text,script,image').length,
        ]
      }, logo.text)
      assert.deepEqual(svg, [0, 5, 0])
      const palette = JSON.parse((await downloadFrom('Save palette')).text)
      const palettes = JSON.parse(await readFile('../design/palettes.json', 'utf8'))
      assert.deepEqual(palette, palettes[id])
      await click('Hide design controls')
      await page.keyboard.press('Escape')
      await click('All designs')
      await click('Website')
    })
  }
  await step('Independent website and admin favorites, notes and mixed navigation', async () => {
    await click('Pick Lagoon website')
    await click('Admin')
    await click('Pick Reef admin console')
    await click('Brand')
    await click('Pick Meridian brand kit')
    await click('My picks 3 selected')
    await field('Notes', dialog).fill('Keep the contour and the row lookup.')
    const txt = await downloadFrom('Save notes', dialog)
    assert.match(
      txt.text,
      /Website — Lagoon[\s\S]*Admin console — Reef[\s\S]*Brand kit — Meridian[\s\S]*Keep the contour/,
    )
    await click('Try this mix', dialog)
    await page.locator('.lagoon .hero').waitFor()
    await click('Open console', page.locator('.web-header'))
    await page.locator('.reef .dashboard').waitFor()
    await click('Brand')
    await heading('Meridian')
    await page.reload()
    await click('My picks 3 selected')
    assert.match(await field('Notes', dialog).inputValue(), /Keep the contour/)
    await page.keyboard.press('Escape')
    await click('All designs')
    await click('Admin')
    await click('Explore Lagoon admin console')
  })
  await step('Replica map, new private peer, pause, resume and lookup', async () => {
    await select('Customer', 'x')
    await see(page.locator('.map-legend'), '2 of 3')
    await click('Inspect Oregon · Excluded')
    await see(dialog, 'Visible orders')
    await click('Close', dialog)
    await click('Add peer')
    await see(dialog, '12 of 12')
    await dialog.getByRole('radio', { name: /São Paulo/ }).check()
    await see(dialog, '9 of 12')
    await dialog.getByRole('radio', { name: /Singapore/ }).check()
    await click('Add peer', dialog)
    await see(root(), '4 of 4')
    await click('Inspect Singapore · Allowed')
    await click('Pause peer', dialog)
    await see(root(), '3 of 4')
    await click('Inspect Singapore · Paused')
    await click('Resume peer', dialog)
    await see(root(), '4 of 4')
    await click('Next design')
    await heading('Traffic monitor')
    await click('24h')
    await see(page.locator('.chart-times'), '24h')
    await page.locator('.chart-plot').focus()
    await page.keyboard.press('ArrowLeft')
    assert.equal(await page.locator('.chart-plot').getAttribute('aria-valuenow'), '94')
    await click('Next design')
    await heading('Where do these orders live?')
    assert.equal(await page.locator('.postcard-panel').count(), 4)
    await select('Customer', 'tide')
    assert.equal(await page.locator('.can-read').count(), 4)
    await select('Customer', 'x')
    await click('Check client view', page.locator('.postcard-panel').first())
    await see(page.locator('.client-orders'), 'No orders visible')
    await click('Check client view', page.locator('.postcard-panel').nth(1))
    await see(page.locator('.client-orders'), '4812')
    await click('Next design')
    await heading('Policy desk')
    await click('Inspect Pip Supply pip')
    await see(page.locator('.inspector'), 'Pip Supply')
    await click('Inspect Kelp Works x')
    await click('Test client access')
    await heading('SQL editor')
  })
  await step('Peer-specific SQL, errors and filtered CSV export', async () => {
    await see(page.locator('.query-count'), '0 rows at Oregon')
    await select('Client peer', 'europe-west3')
    await see(page.locator('.query-count'), '3 rows at Frankfurt')
    await field('SQL query').fill('SELECT * FROM orders; SELECT 1;')
    await click('Run query')
    await see(page.getByRole('alert'), 'one SELECT')
    await click('Customer x')
    await select('Client peer', 'us-west-2')
    await click('All orders')
    const csv = await downloadFrom('CSV')
    assert.equal(csv.text.trim().split('\n').length, 10)
    assert.ok(!csv.text.includes(',x,'))
    await field('SQL query').fill("SELECT count(*) FROM orders WHERE customer_id='x'")
    await page.keyboard.press('Control+Enter')
    assert.equal((await page.locator('.results tbody').innerText()).trim(), '0')
    await click('New order')
    await select('Customer', 'x', dialog)
    await select('Write from', 'us-west-2', dialog)
    await see(dialog, 'blocks this write')
    assert.equal(await btn('Insert order', dialog).isDisabled(), true)
    await select('Write from', 'europe-west3', dialog)
    await click('Insert order', dialog)
    await select('Client peer', 'europe-west3')
    assert.equal((await page.locator('.results tbody').innerText()).trim(), '4')
    await click('Previous design')
    await heading('SQL editor')
    assert.equal((await page.locator('.results tbody').innerText()).trim(), '4')
  })
  await step('Rule preview, denial and re-evaluation on every design', async () => {
    await menu('Residency')
    await page.locator('.rule-list .rule-row .btn').first().click()
    await heading('Edit residency rule')
    await field('GCP', dialog).check()
    await field('Azure', dialog).check()
    await field('Private DC', dialog).check()
    await see(dialog, 'No active peer could serve')
    assert.equal(await btn('Save changes', dialog).isDisabled(), true)
    await field('Private DC', dialog).uncheck()
    await click('Save changes', dialog)
    await see(page.locator('.inspector-summary'), 'AWS, GCP, Azure')
    await menu('SQL editor')
    await click('Customer x')
    await see(page.locator('.query-count'), '0 rows at Frankfurt')
    await select('Client peer', 'dc-sin-1')
    await see(page.locator('.query-count'), '4 rows at Singapore')
    await menu('Peers')
    await page.locator('.peer-chip').filter({ hasText: 'Singapore' }).click()
    await see(dialog, 'No active peer could serve')
    assert.equal(await btn('Pause peer', dialog).isDisabled(), true)
    await page.keyboard.press('Escape')
    await menu('Residency')
    await page.locator('.rule-list .switch-label').click()
    await see(page.locator('.inspector-summary'), 'No customer exclusion')
    await click('New rule', page.locator('.page-heading'))
    await select('Field', 'market', dialog)
    await select('Value', 'EU', dialog)
    await click('Create rule', dialog)
    await see(page.locator('.matrix'), 'Partial')
    await page.locator('.delete-rule').last().click()
    await click('Delete rule', dialog)
    assert.equal(await page.locator('.rule-row').count(), 1)
    await page.locator('.rule-list .switch-label').click()
    await page.locator('.rule-list .rule-row .btn').first().click()
    await field('GCP', dialog).uncheck()
    await field('Azure', dialog).uncheck()
    await click('Save changes', dialog)
  })
  await step('Live subscriptions honor exclusions, pause and catch up after writes', async () => {
    await menu('Changes')
    await select('Client peer', 'us-west-2')
    assert.equal(
      await page
        .locator('.event-list')
        .getByText(/Kelp Works/)
        .count(),
      0,
    )
    await select('Client peer', 'europe-west3')
    await see(page.locator('.event-list'), 'Order #4813')
    await click('Pause subscription')
    const original = await page.locator('.event').count()
    await click('Send a write')
    await select('Write from', 'europe-west3', dialog)
    await click('Insert order', dialog)
    assert.equal(await page.locator('.event').count(), original)
    await click('Resume subscription')
    await see(page.locator('.event-list'), 'Order #4814')
    await click('Simulate 6 writes')
    await btn('Simulate 6 writes').waitFor({ timeout: 10000 })
    await see(page.locator('.event-list'), 'Order #4820')
    await select('Client peer', 'us-west-2')
    assert.equal(
      await page
        .locator('.event-list')
        .getByText(/Kelp Works/)
        .count(),
      0,
    )
    await open('signal/console/stream')
    assert.equal(
      await page
        .locator('.event-list')
        .getByText(/Kelp Works/)
        .count(),
      0,
    )
  })
  await step('Telemetry threshold, collector choices, snapshot recovery and audit trail', async () => {
    await menu('Telemetry')
    await field('CPU threshold').fill('40')
    await see(page.locator('.scaling'), '3 scale-out signals')
    await click('Save threshold')
    await page.getByRole('switch', { name: /Datadog/ }).click()
    await click('Save destinations')
    await menu('Recovery')
    await click('Create snapshot')
    await click('Create snapshot', dialog)
    assert.equal(await page.locator('.snapshot-row').count(), 2)
    await btn('Restore').last().click()
    await see(dialog, 'Active rules will still apply')
    await click('Restore orders', dialog)
    await see(page.locator('.snapshots'), '9 orders now')
    await menu('SQL editor')
    await click('Customer x')
    await see(page.locator('.query-count'), '0 rows at Oregon')
    await select('Client peer', 'europe-west3')
    await see(page.locator('.query-count'), '2 rows at Frankfurt')
    await menu('Audit log')
    await select('Event type', 'Observability')
    const audit = JSON.parse((await downloadFrom('Export JSON')).text)
    assert.equal(audit.length, 3)
    assert.equal(
      audit.every((e) => e.kind === 'Observability'),
      true,
    )
    assert.match(audit[0].detail, /Datadog/)
    await page.keyboard.press('Control+k')
    await field('Search commands', dialog).fill('Tokyo')
    await page.keyboard.press('Enter')
    await heading('Tokyo peer')
    await click('Query here', dialog)
    await see(page.locator('.query-count'), '9 rows at Tokyo')
    await click('Connect')
    await see(dialog, '.atoll.invalid')
    await click('Rust', dialog)
    await see(dialog, 'Atoll::connect')
    await page.keyboard.press('Escape')
    await click('Reset demo', page.locator('.console-top'))
    await click('Reset demo', dialog)
    await see(page.locator('.query-count'), '0 rows at Oregon')
    await menu('Peers')
    assert.equal(await page.locator('.peer-chip').count(), 3)
    await btn('My picks 3 selected').waitFor()
  })
  await step('Default sample write reaches the default subscription', async () => {
    await open('signal/console')
    await click('Send a write')
    await see(dialog, 'will receive this order')
    await click('Insert order', dialog)
    await see(page.locator('.event-list'), 'Order #4813')
    await see(page.locator('.event-list'), 'Tide Studio')
    await click('Reset demo', page.locator('.console-top'))
    await click('Reset demo', dialog)
  })
  await step('Studio picks and notes survive a visit to the selected identity', async () => {
    const saved = () => page.evaluate(() => localStorage.getItem('atoll-studio-favorites-1'))
    const before = await saved()
    assert.match(before, /Keep the contour/)
    await open()
    await page.locator('.atoll .reef-hero').waitFor()
    await click('Open console', page.locator('.web-header'))
    await page.locator('.atoll .reef .dashboard').waitFor()
    await click('Reset demo', page.locator('.console-top'))
    await click('Reset demo', dialog)
    await page.reload()
    await page.locator('.atoll .reef .dashboard').waitFor()
    assert.equal(await saved(), before)
    await open('studio/site')
    await click('My picks 3 selected')
    assert.match(await field('Notes', dialog).inputValue(), /Keep the contour/)
    await page.keyboard.press('Escape')
  })
  await step('Keyboard users can reach and scroll wide SQL results on mobile', async () => {
    await page.setViewportSize({ width: 390, height: 844 })
    await open('admin/sql')
    await click('All orders')
    const results = page.getByRole('region', { name: 'SQL results at Oregon' })
    await btn('CSV').focus()
    await page.keyboard.press('Tab')
    assert.ok(
      await results.evaluate((el) => el === document.activeElement && el.scrollWidth > el.clientWidth),
    )
    await page.keyboard.press('ArrowRight')
    await page.waitForFunction(() => document.querySelector('.results .table-wrap')?.scrollLeft > 0)
  })
  await step('Mobile gallery, menus, editable rules and browser history', async () => {
    await page.setViewportSize({ width: 390, height: 844 })
    for (const [i, name] of names.entries()) {
      await open('studio/site')
      await click('Explore ' + name + ' website')
      await click('Open navigation')
      await click('Enterprise', page.locator('nav.website-menu'))
      await heading('Operations with boundaries.')
      await click('Open console', page.locator('.web-header'))
      await menu('Residency')
      assert.ok(
        await page.locator('.matrix .table-wrap').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      )
      await click('New rule', page.locator('.page-heading'))
      await see(dialog, 'Visible orders after saving')
      assert.equal(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1), true)
      await click('Cancel', dialog)
      await page.goBack()
      await page.locator('.' + brands[i] + ' .dashboard').waitFor()
      await click('All designs')
    }
  })
  await step('Inline build works with in-memory navigation', async () => {
    await page.setViewportSize({ width: 712, height: 810 })
    await open('studio/site', '.generated/inline.html')
    await click('Explore Reef website')
    await click('Open console', page.locator('.web-header'))
    await heading('Where do these orders live?')
    await click('Edit rule')
    await heading('Edit residency rule')
    await click('Cancel', dialog)
    await click('All designs')
    await click('Explore Signal admin console')
    await menu('SQL editor')
    await see(page.locator('.query-count'), '0 rows at Oregon')
    await select('Client peer', 'japaneast')
    await see(page.locator('.query-count'), '3 rows at Tokyo')
  })
  await step('Embedded picks and client access work without browser storage', async () => {
    await page.goto('about:blank')
    await page.setContent('<iframe sandbox="allow-scripts" width="694" height="635"></iframe>')
    await page.locator('iframe').evaluate(
      (el, html) => {
        el.srcdoc = html
      },
      await readFile('.generated/inline.html', 'utf8'),
    )
    const frame = page.frameLocator('iframe')
    await click('Open console', frame.locator('.reef .web-header'))
    await see(frame.locator('.reef-recap'), '2 of 3 peers')
    await click('Check client view', frame.locator('.postcard-panel').first())
    await see(frame.locator('.client-orders'), 'No orders visible')
    await frame.locator('.page-focus').evaluate(() => {
      location.hash = '#/studio/site'
    })
    await see(frame.locator('.storage-note'), 'Storage is unavailable')
    await click('Pick Signal website', frame)
    await click('Admin', frame)
    await click('Pick Meridian admin console', frame)
    await click('My picks 2 selected', frame)
    await click('Try this mix', frame)
    await click('Open console', frame.locator('.signal .web-header'))
    await click('Test client access', frame.locator('.meridian'))
    await see(frame.locator('.query-count'), '0 rows at Oregon')
    await select('Client peer', 'europe-west3', frame)
    await see(frame.locator('.query-count'), '3 rows at Frankfurt')
  })
  assert.deepEqual(errors, [])
  assert.deepEqual(external, [])
  await writeFile(
    '.results/browser-' + engine + '.json',
    JSON.stringify({ reports, errors, external }, null, 2),
  )
  console.log(reports.length + ' checks passed offline, no console errors or remote requests.')
} finally {
  await browser.close()
}
