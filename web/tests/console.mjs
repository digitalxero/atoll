import assert from 'node:assert/strict'
import { readFile, mkdir, writeFile } from 'node:fs/promises'
import { X509Certificate, createHash } from 'node:crypto'
import { chromium, firefox, webkit } from 'playwright'
import { fileURLToPath } from 'node:url'
import { join } from 'node:path'
import { createRequire } from 'node:module'

const home = process.env.ATOLL_HOME
const engine = process.env.ENGINE || 'chromium'
const output = fileURLToPath(new URL('../.results/', import.meta.url))
await mkdir(output, { recursive: true })
const cert = new X509Certificate(await readFile(join(home, 'node.pem')))
const pin = createHash('sha256')
  .update(cert.publicKey.export({ type: 'spki', format: 'der' }))
  .digest('base64')
const origin = 'https://127.0.0.1:' + (Number(process.env.PGPORT) + 11)
const auth = await readFile(join(home, 'client.toml'), 'utf8')
const token = (role) => auth.match(new RegExp('^' + role + ' = "([a-f0-9]{64})"', 'm'))[1]
const browser = await { chromium, firefox, webkit }[engine].launch(
  engine === 'chromium'
    ? { executablePath: process.env.CHROME_PATH, args: ['--ignore-certificate-errors-spki-list=' + pin] }
    : {},
)
const context = await browser.newContext({
  viewport: { width: 1380, height: 960 },
  ignoreHTTPSErrors: engine !== 'chromium',
  reducedMotion: 'reduce',
})
const require = createRequire(import.meta.url)
await context.addInitScript({ path: require.resolve('axe-core/axe.min.js') })
// WebKit sets text-overflow inside the shadow tree of every native select.
// Playwright injects an empty stylesheet for its screenshots. Attribute each
// rejected inline style to its exact source before allowing the test to pass.
let rejectedStyles = 0
let internalStyles = 0
await context.exposeBinding('recordStyleViolation', (_source, target, directive, sample) => {
  if (
    engine === 'webkit' &&
    ((target === 'SELECT' && directive === 'style-src-attr' && sample === 'text-overflow:inherit') ||
      (target === '#document' && directive === 'style-src-elem' && sample === 'body {}'))
  )
    internalStyles++
  else errors.push('CSP violation ' + directive + ' for ' + target)
})
await context.addInitScript(() => {
  document.addEventListener('securitypolicyviolation', (e) =>
    window.recordStyleViolation(e.target.nodeName, e.effectiveDirective, e.sample),
  )
})
const page = await context.newPage()
page.setDefaultTimeout(7500)
const errors = []
const violations = []
const traffic = []
const activity = []
// Keep diagnostic output free of headers, request bodies and cursor values.
function record(req, phase) {
  const path = new URL(req.url()).pathname
  if (!path.startsWith('/v1/')) return
  activity.push([path, phase])
  if (activity.length > 16) activity.shift()
}
page.on('pageerror', (e) => errors.push(e.message))
page.on('request', (req) => {
  if (/^https?:/.test(req.url())) traffic.push(req.url())
  record(req, 'sent')
})
page.on('response', (res) => record(res.request(), res.status()))
page.on('requestfailed', (req) => record(req, 'failed'))
page.on('console', (m) => {
  if (engine === 'webkit' && m.text().startsWith('Refused to apply a stylesheet because')) {
    rejectedStyles++
    return
  }
  if (m.type() === 'error' && !/401|403|400|Failed to load resource/.test(m.text()))
    errors.push(m.text().slice(0, 200))
})
const btn = (name, root = page) => root.getByRole('button', { name, exact: true })
const click = (name, root) => btn(name, root).click()
const see = (exact) => page.getByText(exact, { exact: true }).first().waitFor({ state: 'visible' })
const route = async (name) => {
  if (page.viewportSize().width < 950) await click('Navigation menu')
  await page.getByRole('navigation').getByRole('link', { name, exact: true }).click()
  await page.locator('main h1').waitFor()
}
const login = async (role) => {
  await page.getByLabel('Peer token').fill(token(role))
  await click('Connect')
  await see('Where do these orders live?')
  await see('No access')
}
const capture = async (name) =>
  page.screenshot({ path: join(output, engine + '-' + name + '.png'), fullPage: true, caret: 'initial' })
let audits = 0
const audit = async (name) => {
  const list = await page.evaluate(async () => {
    const result = await window.axe.run(document, {
      runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'] },
    })
    return result.violations.map((v) => ({
      id: v.id,
      targets: v.nodes.slice(0, 3).map((n) => n.target),
      why: v.nodes[0].failureSummary,
    }))
  })
  if (list.length) violations.push({ name, list })
  audits++
}
const layout = async (name) => {
  const widths = [320, 375, 640, 768, 950, 1024, 1090, 1200, 1380]
  for (const width of widths) {
    await page.setViewportSize({ width, height: 920 })
    const size = await page.evaluate(() => document.documentElement.scrollWidth)
    assert.ok(size <= width + 1, [name, width, size].join(' / '))
    if (width === 375 && name === 'home') await capture('phone')
  }
}
const dialog = page.getByRole('dialog')
async function responseFor(path) {
  const res = await page.waitForResponse(origin + '/v1/' + path)
  assert.equal(res.status(), 200, path + ' returned ' + res.status())
  return res.json()
}
async function confirmAction(action, path, refreshRows = false) {
  const button = btn('Confirm ' + action, dialog)
  await button.focus()
  const [reply, scan] = await Promise.all([
    responseFor(path),
    refreshRows ? responseFor('scan') : undefined,
    button.click(),
  ])
  await dialog.waitFor({ state: 'hidden' })
  if (refreshRows) {
    assert.equal(reply.affected, 1)
    assert.equal(scan.revisions[reply.group], reply.index)
    assert.equal(scan.truncated, false)
    return scan.rows
  }
  return reply
}
const runSQL = async (sql) => {
  await page.getByLabel('SQL statement').fill(sql)
  await click('Run SQL')
}
try {
  const res = await page.goto(origin + '/')
  assert.match(res.headers()['content-security-policy'], /frame-ancestors 'none'/)
  await see('Connect to this peer')
  await page.evaluate(() => document.fonts.ready)
  await capture('login')
  await audit('login')
  await layout('login')
  await page.getByLabel('Peer token').fill('a'.repeat(64))
  await click('Connect')
  await page.getByRole('alert').waitFor()
  await login('admin')
  await page.evaluate(() => document.fonts.ready)
  await capture('overview')
  await audit('home')
  await layout('home')
  await page.getByLabel('Customer ID').fill('z')
  await click('Check placement')
  await see('Group 1 · 3 of 3 eligible')
  await page.getByRole('button', { name: /Oregon.*AWS/ }).click()
  await audit('peer dialog')
  await click('Done', dialog)
  await route('Peers')
  await see('Cluster directory')
  await audit('peers')
  await layout('peers')
  await route('Residency')
  await see('Rules for orders')
  await audit('rules')
  await layout('rules')
  await click('View local rows')
  await see('No rows returned by this peer.')
  await click('Insert row')
  await page.getByLabel('Row JSON').fill(
    JSON.stringify({
      customer_id: 'x',
      id: '101',
      market: 'Finland',
      total: '190.25',
      status: 'arrived',
    }),
  )
  await click('Review insert')
  await audit('review write')
  const inserted = await confirmAction('insert', 'write', true)
  assert.deepEqual(
    inserted.map((r) => r.status),
    ['arrived'],
  )
  await see('arrived')
  await capture('table')
  await audit('table')
  await layout('table')
  await click('View row')
  await page
    .getByLabel('Row JSON')
    .fill(
      JSON.stringify({ customer_id: 'x', id: '101', market: 'Japan', total: '190.25', status: 'shipped' }),
    )
  await click('Review update')
  const changed = await confirmAction('update', 'write', true)
  assert.deepEqual(
    changed.map((r) => r.status),
    ['shipped'],
  )
  await see('shipped')
  await route('SQL editor')
  await runSQL('SELECT customer_id, id, status FROM orders ORDER BY id')
  await see('shipped')
  await audit('sql')
  await layout('sql')
  await capture('sql')
  await route('Changes')
  await page.getByLabel('Subscription key').selectOption('customer_id')
  assert.ok(await btn('Start stream').isDisabled())
  await page.getByLabel('Subscription value').fill('x')
  await click('Start stream')
  await see('Live')
  assert.ok(await page.getByLabel('Subscription key').isDisabled())
  await see('snapshot')
  await click('Pause')
  const written = await fetch(origin + '/v1/write', {
    method: 'POST',
    headers: { Authorization: 'Bearer ' + token('writer'), 'Content-Type': 'application/json' },
    body: JSON.stringify({
      table: 'orders',
      mode: 'upsert',
      rows: [{ customer_id: 'x', id: '101', status: 'delivered' }],
    }),
  })
  assert.equal(written.status, 200)
  await click('Resume')
  await see('change')
  await page.locator('summary').filter({ hasText: 'change' }).first().click()
  await page.locator('pre').filter({ hasText: 'delivered' }).waitFor()
  await audit('changes')
  await layout('changes')
  await click('Pause')
  await page.getByLabel('Subscription value').fill('other')
  assert.ok(await btn('Start stream').isVisible())
  assert.equal(await page.getByText('change', { exact: true }).count(), 0)
  await route('Telemetry')
  await see('Peer metrics')
  await page.getByLabel('Filter metrics').fill('lag')
  await see('atoll.raft.lag')
  await audit('telemetry')
  await layout('telemetry')
  await route('Recovery')
  await click('Create checkpoint')
  const checkpoint = await confirmAction('checkpoint', 'admin/checkpoint')
  assert.ok(checkpoint.checkpoints[2] > 0)
  await see('Local checkpoints persisted.')
  await click('Create backup')
  const backup = await confirmAction('backup', 'admin/backup')
  assert.ok(backup.groups.some((g) => g.group === 2 && g.rows === 1))
  await see('Backup created')
  await click('Calculate checksums')
  await see('Copy checksum report')
  await page.evaluate(() => {
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: async (text) => (window.copiedReport = text) },
    })
  })
  await click('Copy checksum report')
  const report = JSON.parse(await page.evaluate(() => window.copiedReport))
  assert.equal(report.algorithm, 'atoll-rows-v1')
  assert.equal(report.table, 'orders')
  assert.deepEqual(
    report.groups.map((g) => g.group),
    [1, 2],
  )
  assert.ok(report.groups.every((g) => /^[0-9a-f]{64}$/.test(g.sha256)))
  const compare = page.getByLabel('Comparison report')
  await compare.fill(JSON.stringify(report))
  await see('Matching checksums for groups 1, 2.')
  report.groups[0].revision++
  report.groups[1].sha256 = 'a'.repeat(64)
  await compare.fill(JSON.stringify(report))
  await page.getByText(/Checksum mismatch in groups 2\. Different revisions in groups 1/).waitFor()
  report.cluster = 'unrelated'
  await compare.fill(JSON.stringify(report))
  await see('Choose a report for the same cluster, table and algorithm.')
  await compare.clear()
  await audit('recovery')
  await layout('recovery')
  await route('Tables')
  await click('View row')
  await page.getByLabel('Delete this row').check()
  await click('Review delete')
  assert.deepEqual(await confirmAction('delete', 'write', true), [])
  await see('No rows returned by this peer.')
  await click('Sign out')
  await login('reader')
  await route('Tables')
  await see('No rows returned by this peer.')
  assert.equal(await btn('Insert row').count(), 0)
  await route('Recovery')
  assert.equal(await btn('Create backup').isDisabled(), true)
  assert.equal(await btn('Calculate checksums').isDisabled(), true)
  assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0)
  assert.equal((await context.cookies()).length, 0)
  await page.reload()
  await see('Connect to this peer')
  assert.ok(traffic.every((u) => u.startsWith(origin + '/') && !u.includes(token('admin'))))
  await writeFile(join(output, engine + '-audit.json'), JSON.stringify(violations, null, 2))
  assert.deepEqual(violations, [])
  assert.deepEqual(errors, [])
  assert.equal(rejectedStyles, internalStyles)
  console.log(
    engine +
      ' verified authenticated console, three-location routing, mutations, streams, recovery, roles, no persistent credentials, ' +
      audits +
      ' axe audits and 81 layouts',
  )
} catch (e) {
  console.error('Last API activity', activity)
  console.error('Open dialog', await dialog.locator('h2').allTextContents())
  console.error('Alert count', await page.getByRole('alert').count())
  await capture('failure')
  await writeFile(join(output, engine + '-failures.json'), JSON.stringify({ errors, violations }, null, 2))
  throw e
} finally {
  await browser.close()
}
