import assert from 'node:assert/strict'
import { cp, mkdtemp, mkdir, readFile, readdir, rm, symlink, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'

const exec = promisify(execFile)
const repository = fileURLToPath(new URL('../../', import.meta.url))
const production = 'https://atoll.digitalxero.dev/'
const endpoint = 'https://analytics-fixture.goatcounter.com/count'
const read = (path) => readFile(path, 'utf8')

// Real builds in a disposable fixture avoid changing the maintainer's account
// setting or the site's output. All browser traffic is intercepted, never live.
export async function verifyAnalytics(browser) {
  const fixture = await mkdtemp(join(tmpdir(), 'atoll-analytics-'))
  const web = join(fixture, 'web')
  const output = join(fixture, 'public')
  let scenarios = 0
  try {
    await mkdir(web)
    for (const path of ['scripts', 'site'])
      await cp(join(repository, 'web', path), join(web, path), { recursive: true })
    for (const path of ['node_modules', 'embedded', 'src'])
      await symlink(join(repository, 'web', path), join(web, path))
    for (const path of ['Cargo.toml', 'docs', 'design', 'deploy', 'benchmarks'])
      await symlink(join(repository, path), join(fixture, path))
    const config = (accountCode) =>
      writeFile(join(web, 'site/analytics.json'), JSON.stringify({ accountCode }))
    const build = () => exec(process.execPath, ['scripts/site.mjs'], { cwd: web })

    async function visit({ url = production, init, beacon, referrer, referer, hidden = false } = {}) {
      const context = await browser.newContext()
      const hits = []
      const unexpected = []
      const errors = []
      const violations = []
      const pendingHits = new Set()
      const waitForHits = (count) =>
        new Promise((resolve, reject) => {
          const timer = setTimeout(() => {
            pendingHits.delete(check)
            reject(new Error(`Expected ${count} analytics requests, received ${hits.length}`))
          }, 5000)
          const check = () => {
            if (hits.length < count) return
            clearTimeout(timer)
            pendingHits.delete(check)
            resolve()
          }
          pendingHits.add(check)
          check()
        })
      await context.addInitScript(
        ({ init, beacon, referrer, hidden }) => {
          for (const [key, value] of Object.entries(init || {})) {
            const target = key === 'windowDnt' ? window : navigator
            Object.defineProperty(target, key === 'windowDnt' ? 'doNotTrack' : key, { value })
          }
          if (referrer !== undefined) Object.defineProperty(document, 'referrer', { value: referrer })
          if (hidden) {
            window.analyticsVisible = false
            Object.defineProperty(document, 'visibilityState', {
              get: () => (window.analyticsVisible ? 'visible' : 'hidden'),
            })
          }
          if (beacon === 'false') navigator.sendBeacon = () => false
          if (beacon === 'throw')
            navigator.sendBeacon = () => {
              throw new Error('blocked')
            }
          if (beacon === 'missing') Object.defineProperty(navigator, 'sendBeacon', { value: undefined })
          document.addEventListener('securitypolicyviolation', (event) => {
            window.analyticsViolations ||= []
            window.analyticsViolations.push(event.violatedDirective)
          })
        },
        { init, beacon, referrer, hidden },
      )
      await context.route('**/*', async (route) => {
        const request = route.request()
        const target = new URL(request.url())
        if (target.origin === new URL(endpoint).origin) {
          hits.push({
            url: target,
            method: request.method(),
            headers: request.headers(),
            body: request.postData(),
          })
          for (const check of pendingHits) check()
          return route.fulfill({ status: 204 })
        }
        if (target.origin !== new URL(url).origin) {
          unexpected.push(request.url())
          return route.abort()
        }
        const pathname = target.pathname === '/' ? '/index.html' : target.pathname
        try {
          const path = join(output, pathname)
          const body = await readFile(path)
          const contentType = pathname.endsWith('.html')
            ? 'text/html'
            : pathname.endsWith('.js')
              ? 'text/javascript'
              : pathname.endsWith('.css')
                ? 'text/css'
                : undefined
          return route.fulfill({ body, contentType })
        } catch {
          unexpected.push(request.url())
          return route.abort()
        }
      })
      const page = await context.newPage()
      page.on('pageerror', (error) => errors.push(error.message))
      await page.goto(url, { waitUntil: 'networkidle', referer })
      const close = async () => {
        violations.push(...(await page.evaluate(() => window.analyticsViolations || [])))
        assert.deepEqual(unexpected, [], 'unapproved requests')
        assert.deepEqual(errors, [], 'page errors')
        assert.deepEqual(violations, [], 'CSP violations')
        assert.equal(await page.evaluate(() => document.cookie), '')
        assert.equal(await page.evaluate(() => localStorage.length + sessionStorage.length), 0)
        await context.close()
        scenarios++
      }
      return { page, context, hits, close, waitForHits }
    }

    await config('')
    await build()
    const docs = (await readdir(join(output, 'docs'))).filter((path) => path.endsWith('.html'))
    const pages = ['index.html', ...docs.map((path) => 'docs/' + path)]
    const sandbox = await read(join(output, 'demo/index.html'))
    const sandboxJs = await read(join(output, 'demo/sandbox.js'))
    for (const path of pages) {
      const html = await read(join(output, path))
      assert.match(html, /connect-src 'none'/)
      assert.doesNotMatch(html, /<script[^>]+analytics\.js|class="wrap analytics-privacy"/)
    }
    await assert.rejects(read(join(output, 'analytics.js')), { code: 'ENOENT' })
    const disabled = await visit({ url: production + '?utm_campaign=launch' })
    await disabled.page.getByRole('link', { name: 'Docs', exact: true }).click()
    await disabled.page.waitForLoadState('networkidle')
    assert.equal(disabled.hits.length, 0)
    await disabled.close()

    // Configuration cannot inject HTML, broaden CSP or redirect analytics.
    for (const code of [
      null,
      123,
      'https://evil.test',
      'abc.example',
      '-abc',
      'ABC',
      'a'.repeat(64),
      'x\"; connect-src *',
    ]) {
      await config(code)
      await assert.rejects(build(), /Invalid GoatCounter accountCode/)
    }
    await config('analytics-fixture')
    await build()
    for (const path of pages) {
      const html = await read(join(output, path))
      assert.match(html, /connect-src https:\/\/analytics-fixture.goatcounter.com\/count;/)
      assert.match(html, /script-src 'self';/)
      assert.match(html, /img-src 'self';/)
      assert.match(html, /name="referrer" content="no-referrer"/)
      assert.match(html, /class="wrap analytics-privacy"/)
      assert.equal((html.match(/src="[^\"]*analytics\.js"/g) || []).length, 1)
      assert.match(
        html,
        new RegExp('data-analytics-path="' + (path === 'index.html' ? '/atoll/' : '/atoll/' + path) + '"'),
      )
    }
    assert.equal(await read(join(output, 'demo/index.html')), sandbox)
    assert.equal(await read(join(output, 'demo/sandbox.js')), sandboxJs)
    assert.doesNotMatch(await read(join(repository, 'web/embedded/console.js')), /goatcounter|atoll-click-/)

    const landing = await visit({
      url:
        production +
        '?utm_source=newsletter&utm_medium=email&utm_campaign=launch&utm_term=database&utm_content=hero&ref=partner&token=private&email=person%40example.com#secret',
      referrer: 'https://news.ycombinator.com/item?id=private#secret',
    })
    const view = landing.hits[0]
    assert.equal(landing.hits.length, 7)
    assert.equal(view.method, 'POST')
    assert.equal(view.body, null)
    assert.equal(view.headers.referer, undefined)
    assert.equal(view.url.pathname, '/count')
    assert.equal(view.url.searchParams.get('p'), '/atoll/')
    assert.equal(view.url.searchParams.get('r'), 'https://news.ycombinator.com')
    assert.equal(
      view.url.searchParams.get('q'),
      '?utm_source=newsletter&utm_medium=email&utm_campaign=launch&utm_term=database&utm_content=hero&ref=partner',
    )
    assert.deepEqual(
      landing.hits.slice(1).map((hit) => hit.url.searchParams.get('p')),
      [
        'atoll-utm-source-newsletter',
        'atoll-utm-medium-email',
        'atoll-utm-campaign-launch',
        'atoll-utm-term-database',
        'atoll-utm-content-hero',
        'atoll-ref-partner',
      ],
    )
    for (const hit of landing.hits) {
      assert.deepEqual(
        [...hit.url.searchParams.keys()].sort(),
        hit === view ? ['p', 'q', 'r'] : ['e', 'p', 'r'],
      )
      assert.doesNotMatch(hit.url.href, /private|secret|person|token|email%3D/)
      if (hit !== view) {
        assert.equal(hit.url.searchParams.get('e'), 'true')
        assert.equal(hit.url.searchParams.get('r'), '')
      }
    }
    // Executing the same bundle a second time must not bind or count again.
    await landing.page.evaluate(
      () =>
        new Promise((resolve) => {
          const script = document.createElement('script')
          script.src = '/analytics.js'
          script.dataset.analyticsPath = '/atoll/'
          script.onload = resolve
          document.head.append(script)
        }),
    )
    await landing.page.waitForLoadState('networkidle')
    assert.equal(landing.hits.length, 7)
    await landing.page.setViewportSize({ width: 320, height: 900 })
    assert.ok(await landing.page.locator('.analytics-privacy').isVisible())
    assert.ok(await landing.page.evaluate(() => document.documentElement.scrollWidth <= 321))
    await landing.close()

    for (const referrer of [
      'https://www.reddit.com/r/rust?token=private',
      'https://lobste.rs/s/private',
      '',
      'not-a-url',
      'file:///private',
      'data:text/plain,private',
    ]) {
      const session = await visit({ referrer })
      assert.equal(session.hits.length, 1)
      assert.equal(
        session.hits[0].url.searchParams.get('r'),
        referrer.startsWith('https:') ? new URL(referrer).origin : '',
      )
      await session.close()
    }
    const incoming = await visit({ referer: 'https://news.ycombinator.com/item?id=123' })
    assert.equal(incoming.hits[0].url.searchParams.get('r'), 'https://news.ycombinator.com')
    await incoming.close()

    const rejected = await visit({
      url:
        production +
        '?utm_source=a&utm_source=b&utm_medium=person%40example.com&utm_campaign=https%3A%2F%2Fsecret.test&utm_term=free+text&utm_content=' +
        'a'.repeat(65) +
        '&ref=%0Asecret&campaign=private&src=private&source=private',
    })
    assert.equal(rejected.hits.length, 1)
    assert.equal(rejected.hits[0].url.searchParams.get('q'), null)
    await rejected.close()
    const bounded = await visit({ url: production + '?utm_content=' + 'a'.repeat(64) })
    assert.equal(bounded.hits.length, 2)
    await bounded.close()

    for (const path of docs) {
      const session = await visit({ url: production + 'docs/' + path })
      assert.equal(session.hits.length, 1)
      assert.equal(session.hits[0].url.searchParams.get('p'), '/atoll/docs/' + path)
      await session.close()
    }
    const demo = await visit({ url: production + 'demo/index.html' })
    assert.equal(demo.hits.length, 0)
    await demo.close()

    const clicks = await visit()
    const cases = [
      ['https://gitlab.com/digitalxero/atoll', 'repo-gitlab'],
      ['https://gitlab.com/digitalxero/atoll/-/releases', 'repo-gitlab'],
      ['https://github.com/digitalxero', 'repo-github'],
      ['https://github.com/digitalxero/atoll', 'repo-github'],
      ['https://github.com/djgilcrease/atoll', 'repo-github'],
      ['/docs/quickstart.html', 'docs'],
      ['https://docs.example.com/guide', 'docs'],
      ['https://example.com/docs/start', 'docs'],
      ['/demo/index.html', 'demo'],
      ['https://demo.example.com/', 'demo'],
      ['https://example.com/demo/', 'demo'],
      ['https://discord.gg/example', 'discord'],
      ['https://discord.com/invite/example', 'discord'],
      ['https://example.com/guide', 'docs', 'docs'],
      ['https://example.com/try', 'demo', 'demo'],
      ['https://example.com/community', 'discord', 'discord'],
      ['https://gitlab.com/digitalxero/atoll-other', null],
      ['https://gitlab.com.evil.test/digitalxero/atoll', null],
      ['https://github.com/digitalxero-other/atoll', null],
      ['https://discord.com/channels/example', null],
      ['mailto:private@example.com', null],
      ['#placement', null],
      ['/docs/security.html', null, ''],
      ['/docs/security.html', null, 'unknown-private'],
    ]
    // Dynamic anchors with nested SVG targets exercise delegation. The final
    // test listener prevents navigation only after observing our handler.
    await clicks.page.evaluate((cases) => {
      window.analyticsDefaults = []
      const stop = (event) => {
        window.analyticsDefaults.push(event.defaultPrevented)
        event.preventDefault()
      }
      document.addEventListener('click', stop)
      document.addEventListener('auxclick', stop)
      for (const [href, , override] of cases) {
        const link = document.createElement('a')
        link.href = href
        if (override !== undefined) link.dataset.analytics = override
        link.innerHTML = '<svg><path></path></svg>'
        document.body.append(link)
        for (const [type, button] of [
          ['click', 0],
          ['click', 1],
          ['auxclick', 1],
          ['auxclick', 0],
          ['auxclick', 2],
        ])
          link
            .querySelector('path')
            .dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, button }))
      }
    }, cases)
    await clicks.waitForHits(1 + cases.filter(([, kind]) => kind).length * 2)
    await clicks.page.waitForLoadState('networkidle')
    assert.deepEqual(
      clicks.hits.slice(1).map((hit) => hit.url.searchParams.get('p')),
      cases.flatMap(([, kind]) => (kind ? ['atoll-click-' + kind, 'atoll-click-' + kind] : [])),
    )
    assert.ok(
      (await clicks.page.evaluate(() => window.analyticsDefaults)).every((value) => value === false),
    )
    await clicks.close()

    const navigate = await visit()
    await navigate.page.getByRole('link', { name: 'Docs', exact: true }).click()
    await navigate.page.waitForURL(production + 'docs/quickstart.html')
    await navigate.page.waitForLoadState('networkidle')
    assert.deepEqual(
      navigate.hits.map((hit) => hit.url.searchParams.get('p')),
      ['/atoll/', 'atoll-click-docs', '/atoll/docs/quickstart.html'],
    )
    await navigate.close()

    for (const init of [
      { doNotTrack: '1' },
      { doNotTrack: 'yes' },
      { globalPrivacyControl: true },
      { windowDnt: '1' },
    ]) {
      const session = await visit({ init })
      await session.page.getByRole('link', { name: 'Docs', exact: true }).click()
      await session.page.waitForLoadState('networkidle')
      assert.equal(session.hits.length, 0)
      await session.close()
    }
    for (const url of [
      'http://localhost/',
      'http://127.0.0.1/',
      'https://preview.atoll.digitalxero.dev/',
      'https://digitalxero.gitlab.io/',
      'http://atoll.digitalxero.dev/',
      'https://atoll.digitalxero.dev:444/',
    ]) {
      const session = await visit({ url })
      assert.equal(session.hits.length, 0)
      await session.close()
    }
    const framed = await visit()
    const parent = await framed.context.newPage()
    await parent.setContent('<iframe src="' + production + 'docs/quickstart.html"></iframe>', {
      waitUntil: 'networkidle',
    })
    await parent.frameLocator('iframe').locator('h1').waitFor()
    assert.equal(framed.hits.length, 1, 'the framed guide must not send another pageview')
    await parent.close()
    await framed.close()

    const hidden = await visit({ hidden: true })
    assert.equal(hidden.hits.length, 0)
    await hidden.page.evaluate(() => {
      window.analyticsVisible = true
      document.dispatchEvent(new Event('visibilitychange'))
      document.dispatchEvent(new Event('visibilitychange'))
    })
    await hidden.waitForHits(1)
    await hidden.page.waitForLoadState('networkidle')
    assert.equal(hidden.hits.length, 1)
    await hidden.close()

    const local = await browser.newContext()
    const localRequests = []
    await local.route('https://**/*', (route) => {
      localRequests.push(route.request().url())
      return route.abort()
    })
    const file = await local.newPage()
    await file.goto(pathToFileURL(join(output, 'index.html')).href, { waitUntil: 'networkidle' })
    assert.equal(await file.locator('script[src$="analytics.js"]').count(), 1)
    assert.equal(await file.locator('[data-atoll-analytics]').count(), 0)
    assert.deepEqual(localRequests, [])
    await local.close()
    scenarios++

    for (const beacon of ['false', 'throw', 'missing']) {
      const session = await visit({ beacon })
      assert.equal(session.hits.length, 1)
      assert.equal(session.hits[0].method, 'GET')
      assert.equal(session.hits[0].headers.referer, undefined)
      await session.close()
    }
    // Even every network operation throwing must leave UI interactions usable.
    const failure = await visit()
    await failure.page.evaluate(() => {
      navigator.sendBeacon = () => {
        throw new Error('offline')
      }
      window.fetch = () => Promise.reject(new Error('offline'))
    })
    await failure.page.getByRole('link', { name: 'Try a placement rule', exact: true }).click()
    await failure.page.getByRole('button', { name: 'Check client view in Oregon', exact: true }).click()
    await failure.page.keyboard.press('Escape')
    await Promise.all([
      failure.page.waitForURL(production + 'docs/quickstart.html'),
      failure.page.getByRole('link', { name: 'Docs', exact: true }).click(),
    ])
    await failure.page.waitForLoadState('networkidle')
    await failure.close()
    console.log(
      'Analytics passed disabled/enabled builds, invalid settings and ' +
        scenarios +
        ' mocked browser scenarios',
    )
  } finally {
    await rm(fixture, { recursive: true, force: true })
  }
}
