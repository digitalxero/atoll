// Build a self-contained Pages directory that also works below /atoll/.
import { mkdir, copyFile, readFile, writeFile, rm, readdir } from 'node:fs/promises'
import { h } from 'preact'
import { render } from 'preact-render-to-string'
import { build } from 'esbuild'
import {
  ArrowUpRight,
  ArrowRight,
  ArrowDown,
  ChevronDown,
  Menu,
  Copy,
  Info,
  Network,
  ArchiveRestore,
  Activity,
  X,
} from 'lucide-preact'
import sharp from 'sharp'
import MarkdownIt from 'markdown-it'
import { measurements } from './measurements.mjs'

const out = '../public/'
const read = (path) => readFile(path, 'utf8')
const write = (path, data) => writeFile(out + path, data)
const copy = (src, path) => copyFile(src, out + path)
const source = 'https://gitlab.com/digitalxero/atoll'
// Public account code only. Empty keeps the original offline/no-network policy.
const { accountCode } = JSON.parse(await read('site/analytics.json'))
if (
  typeof accountCode !== 'string' ||
  (accountCode !== '' && !/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(accountCode))
)
  throw new Error('Invalid GoatCounter accountCode: use an empty string or a lowercase DNS label')
const analyticsEndpoint = accountCode ? `https://${accountCode}.goatcounter.com/count` : ''
// Guides and measured results can be updated after publishing the server.
const guideRef = /^[a-f0-9]{40}$/.test(process.env.CI_COMMIT_SHA ?? '') ? process.env.CI_COMMIT_SHA : 'main'
const tag = 'v' + (await read('../Cargo.toml')).match(/^version = "(.*?)"/m)[1]
const escape = (s) =>
  s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;')
const icon = (name, size = 18) => render(h(name, { 'aria-hidden': true, size }))
const topics = {
  quickstart: 'Try three peers',
  install: 'Install Atoll',
  placement: 'Row placement',
  clients: 'Live clients',
  protocol: 'Native protocol',
  compatibility: 'PostgreSQL',
  architecture: 'Replication',
  operations: 'Operations',
  observability: 'Observability',
  performance: 'Performance',
  security: 'Security',
  release: 'Release process',
}
const links = Object.entries(topics)
const docs = await readdir('../docs')
for (const name of docs)
  if (name.endsWith('.md') && !topics[name.slice(0, -3)])
    throw new Error('Missing guide in navigation: ' + name)
const lang = {
  typescript: [
    'TypeScript',
    `// Start with an authenticated client.
for await (const event of db.changes('orders', {
  snapshot: true
})) {
  if (event.kind === 'reset') break
  console.log(event)
}`,
  ],
  go: [
    'Go',
    `stream, err := db.Changes(ctx, "orders", "", true)
if err != nil { return err }
defer stream.Close()
for {
    event, err := stream.Next()
    if err != nil { return err }
    if event["kind"] == "reset" { break }
    fmt.Println(event)
}`,
  ],
  rust: [
    'Rust',
    `use atoll_client::Kind;
use futures::StreamExt;

let mut feed = db.changes("orders", None, true).await?;
while let Some(item) = feed.next().await {
    let event = item?;
    if event.kind == Kind::Reset { break }
    println!("{:?}", event.kind);
}`,
  ],
  python: [
    'Python',
    `# Use a configured Atoll client.
with db.changes("orders", snapshot=True) as feed:
    for event in feed:
        if event["kind"] == "reset":
            break
        print(event)`,
  ],
}
const logo = (path) =>
  `<a class="logo" href="${path}index.html" aria-label="Atoll home"><img alt="Atoll" width="185" height="66" src="${path}logo.svg" /></a>`
function elements(path, analyticsPath) {
  const home = path === './' ? '' : path + 'index.html'
  const meta = `<meta charset="utf-8" />
    <meta name="viewport" content="width=device-width,initial-scale=1" />
    <meta name="theme-color" content="#fffae9" />
    <meta name="referrer" content="no-referrer" />
    <meta http-equiv="Content-Security-Policy" content="default-src 'none'; connect-src ${analyticsEndpoint || "'none'"}; script-src 'self'; style-src 'self'; font-src data:; img-src 'self'; base-uri 'none'; form-action 'none'" />
    <link rel="icon" href="${path}mark.svg" type="image/svg+xml" />
    <link rel="stylesheet" href="${path}fonts.css">
    <link rel="stylesheet" href="${path}site.css">
    <script src="${path}site.js" defer></script>${
      analyticsEndpoint
        ? `
    <script src="${path}analytics.js" data-analytics-path="${analyticsPath}" defer></script>`
        : ''
    }`
  const header = `<a class="skip" href="#main">Skip to content</a>
   <header class="header wrap">
   ${logo(path)}
   <nav id="links" aria-label="Main">
    <a href="${home}#placement">Placement</a><a href="${home}#clients">Clients</a>
    <a href="${path}docs/quickstart.html">Docs</a>
    <a href="${path}demo/index.html">Console demo</a>
    <a href="${source}">GitLab${icon(ArrowUpRight, 16)}</a>
   </nav>
   <a class="button" href="${home}#preview">Get the preview ${icon(ArrowDown)}</a>
   <button class="menu" aria-label="Menu" aria-controls="links" aria-expanded="false">${icon(Menu, 21)}</button>
   </header>`
  const footer = `<footer><div class="bottom wrap">${logo(path)}
   <nav aria-label="Footer">
     <a href="${path}docs/quickstart.html">Guides</a><a href="${path}docs/performance.html">Benchmarks</a>
     <a href="${path}docs/security.html">Security</a><a href="${source}/-/tree/${tag}/design">Brand</a>
     <a href="${source}/-/releases/${tag}">Release notes</a>
     <a href="${path}licenses.txt">Licenses</a>
   </nav><small>MIT · ${tag}</small></div>${analyticsEndpoint ? `<p class="wrap analytics-privacy">This public website uses cookieless GoatCounter analytics for pageviews, campaign labels and link clicks. No cookies or visitor storage. Do Not Track and Global Privacy Control are honored. <a href="${path}docs/security.html#website-analytics">Website privacy</a></p>` : ''}</footer>`
  return { META: meta, HEADER: header, FOOTER: footer }
}

await rm(out, { recursive: true, force: true })
for (const path of ['', 'docs', 'demo']) await mkdir(out + path, { recursive: true })
for (const [from, to] of Object.entries({
  'embedded/fonts.css': 'fonts.css',
  'embedded/licenses.txt': 'licenses.txt',
  '../design/logos/reef.svg': 'logo.svg',
  '../design/marks/reef.svg': 'mark.svg',
  'site/sandbox.html': 'demo/index.html',
  'site/sandbox.css': 'demo/sandbox.css',
  'src/console.css': 'demo/console.css',
  'site/site.css': 'site.css',
  '../deploy/keys/atoll.asc': 'atoll.asc',
  '../deploy/keys/cosign.pub': 'cosign.pub',
}))
  await copy(from, to)
for (const name of ['logo.svg', 'licenses.txt']) await copy(out + name, 'demo/' + name)
await sharp('../design/art/reef.png')
  .webp({ quality: 90, effort: 6 })
  .toFile(out + 'reef.webp')
const bundle = {
  bundle: true,
  target: 'es2022',
  minify: true,
  legalComments: 'none',
  jsx: 'automatic',
  jsxImportSource: 'preact',
}
for (const [entry, file] of [
  ['site/site.ts', 'site.js'],
  ['site/sandbox.tsx', 'demo/sandbox.js'],
])
  await build({ ...bundle, entryPoints: [entry], outfile: out + file, format: 'iife' })
if (analyticsEndpoint)
  await build({
    ...bundle,
    entryPoints: ['site/analytics.ts'],
    outfile: out + 'analytics.js',
    format: 'iife',
    define: { GOATCOUNTER_ENDPOINT: JSON.stringify(analyticsEndpoint) },
  })
const svg = await build({
  ...bundle,
  entryPoints: ['src/Postcard.tsx'],
  write: false,
  platform: 'node',
  format: 'esm',
})
const { Postcard } = await import(
  'data:text/javascript;base64,' + Buffer.from(svg.outputFiles[0].contents).toString('base64')
)
const cards = [
  ['Oregon', 'aws', 'AWS', 'us-west-2'],
  ['Frankfurt', 'gcp', 'Google Cloud', 'europe-west3'],
  ['Tokyo', 'azure', 'Azure', 'japaneast'],
]
const blocks = {
  ...elements('./', '/atoll/'),
  SOURCE: source,
  TAG: tag,
  UP: icon(ArrowUpRight, 17),
  ARROW: icon(ArrowRight, 19),
  DOWN: icon(ChevronDown),
  CLOSE: icon(X),
  COPY: icon(Copy),
  INFO: icon(Info, 22),
  NETWORK: icon(Network),
  ACTIVITY: icon(Activity),
  BACKUP: icon(ArchiveRestore),
  WAVE: `<svg viewBox="0 0 1440 50" preserveAspectRatio="none"><path d="M-60 28${'q26 22 52 0t52 0'.repeat(15)}v40H-60Z" fill="#ffdf69" stroke="#31213f" stroke-width="2.5"/></svg>`,
  CARDS: cards
    .map(
      (
        [city, provider, name, region],
        index,
      ) => `<article class="island${index ? '' : ' off'}" data-city="${city}" data-provider="${provider}">
   ${render(h(Postcard, { peer: { provider, region }, index }))}
   <div class="island-body">
   <div class="place"><h3>${city}</h3><span class="state">${index ? '3 orders' : 'No access'}</span></div>
   <p class="address">${name} · ${region}</p><p class="access">${index ? 'Can store, read and write' : 'No storage, reads or writes'}</p>
   <button class="button" aria-label="Check client view in ${city}">Check client view ${icon(ArrowRight, 16)}</button></div></article>`,
    )
    .join(''),
  LANGUAGES: Object.entries(lang)
    .map(
      ([id, [name, sample]], i) =>
        `<button type="button" data-language="${id}" aria-pressed="${!i}">${name}</button><span hidden id="example-${id}">${escape(sample)}</span>`,
    )
    .join(''),
  SNIPPET: escape(lang.typescript[1]),
}
const home = (await read('site/index.html')).replace(/\{\{([A-Z]+)\}\}/g, (_m, k) => {
  if (!(k in blocks)) throw new Error('Unknown site field ' + k)
  return blocks[k]
})
await write('index.html', home)
const md = new MarkdownIt({ html: false })
const linkOpen = md.renderer.rules.link_open
md.renderer.rules.link_open = (tokens, i, opts, env, self) => {
  const token = tokens[i]
  const href = token.attrGet('href') ?? ''
  if (/^\.\.?\//.test(href)) {
    const guide = href.match(/^\.\/([\w-]+)\.md(#[\w-]+)?$/)
    const ref = href.startsWith('../benchmarks/') ? guideRef : tag
    token.attrSet(
      'href',
      guide && topics[guide[1]]
        ? './' + guide[1] + '.html' + (guide[2] || '')
        : source + '/-/blob/' + ref + '/' + href.replace(/^\.\.\//, '').replace(/^\.\//, 'docs/'),
    )
  }
  return linkOpen ? linkOpen(tokens, i, opts, env, self) : self.renderToken(tokens, i, opts)
}
md.renderer.rules.heading_open = (tokens, i, opts, _env, self) => {
  const text = tokens[i + 1].content
  tokens[i].attrSet(
    'id',
    text
      .toLowerCase()
      .replace(/[^a-z0-9 ]/g, '')
      .trim()
      .replace(/\s+/g, '-'),
  )
  return self.renderToken(tokens, i, opts)
}
let count = 0
for (const [i, [id, title]] of links.entries()) {
  if (!docs.includes(id + '.md')) {
    if (process.argv.includes('--draft')) continue
    throw new Error('Missing guide ' + id)
  }
  const text = await read('../docs/' + id + '.md')
  const { META, HEADER, FOOTER } = elements('../', '/atoll/docs/' + id + '.html')
  const html = id === 'performance' ? await measurements(text, md, guideRef) : md.render(text)
  const next = links[(i + 1) % links.length]
  const nav = links
    .map(
      ([key, label]) => `<a href="./${key}.html"${key === id ? ' aria-current="page"' : ''}>${label}</a>`,
    )
    .join('')
  await write(
    'docs/' + id + '.html',
    `<!doctype html><html lang="en"><head>${META}<title>${title} · Atoll guides</title></head>
  <body class="docs">${HEADER}<main class="reading wrap" id="main">
  <aside><span class="eyebrow">Guides · ${tag}</span><nav aria-label="Guides">${nav}</nav></aside>
  <article class="prose">${html}<div class="edit"><a href="${source}/-/blob/${guideRef}/docs/${id}.md">Source on GitLab ${icon(ArrowUpRight, 15)}</a>
  <a href="./${next[0]}.html">${next[1]} ${icon(ArrowRight, 16)}</a></div></article>
  </main>${FOOTER}</body></html>`,
  )
  count++
}
console.log('Built the Reef site, console demo and ' + count + ' operator guides for ' + tag)
