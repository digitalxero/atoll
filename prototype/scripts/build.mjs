import { makeLogos } from './logos.mjs'
import { brands, selectedBrand } from '../src/identities.ts'
import { existsSync } from 'node:fs'
import { build } from 'esbuild'
import { readFile, writeFile, mkdir } from 'node:fs/promises'
import { geoContains } from 'd3-geo'
import { feature } from 'topojson-client'
import sharp from 'sharp'

const read = (path) => readFile(path, 'utf8')
const out = '.generated'
await mkdir(out, { recursive: true })
const names = Object.keys(brands)
const fonts = [
  ['DM Sans', 'dm-sans', 'standard', '100 1000'],
  ['Bricolage Grotesque', 'bricolage-grotesque', 'standard', '200 800'],
  ['Newsreader', 'newsreader', 'standard', '200 800'],
  ['Space Grotesk', 'space-grotesk', 'wght', '300 700'],
  ['IBM Plex Mono', 'ibm-plex-mono', '400', '400'],
]
let fontCSS = ''
const notices = ['preact', 'lucide-preact', 'world-atlas']
for (const [family, id, variant, weight] of fonts) {
  const pkg = (variant === '400' ? '@fontsource/' : '@fontsource-variable/') + id
  const woff = await readFile(
    'node_modules/' + pkg + '/files/' + id + '-latin-' + variant + '-normal.woff2',
  )
  fontCSS += `@font-face{font-family:"${family}";src:url(data:font/woff2;base64,${woff.toString('base64')}) format("woff2");font-style:normal;font-weight:${weight};font-display:swap}`
  notices.push(pkg)
}
let credits = 'Atoll design study\nMap data from Natural Earth via world-atlas.\n'
for (const dep of notices)
  credits += '\n' + dep + '\n' + (await read('node_modules/' + dep + '/LICENSE')) + '\n'
await writeFile('../design/THIRD_PARTY.txt', credits)

// Compress geographic data to a small dot map. The console uses the same
// equirectangular projection for the peer locations and the land mask.
const topo = JSON.parse(await read('node_modules/world-atlas/land-110m.json'))
const land = feature(topo, topo.objects.land)
const mask = out + '/land-110m-v1.path'
let dots
if (existsSync(mask)) dots = await read(mask)
else {
  const coords = []
  for (let y = 4; y < 384; y += 6) {
    for (let x = 3 + (y % 12 === 4 ? 0 : 3); x < 960; x += 6) {
      if (geoContains(land, [(x * 360) / 960 - 180, 80 - (y * 360) / 960])) coords.push(`M${x} ${y}h.1`)
    }
  }
  dots = coords.join('')
  await writeFile(mask, dots)
}
const marks = Object.fromEntries(
  await Promise.all(names.map(async (id) => [id, (await read('../design/marks/' + id + '.svg')).trim()])),
)
const logos = await makeLogos(marks)
await writeFile(
  '../design/palettes.json',
  JSON.stringify(Object.fromEntries(names.map((id) => [id, brands[id].colors])), null, 2) + '\n',
)
const styles = await build({ entryPoints: ['src/index.css'], bundle: true, write: false, minify: true })
const app = await build({
  entryPoints: ['src/index.tsx'],
  write: false,
  minify: true,
  bundle: true,
  target: ['chrome109', 'firefox112', 'safari16.4'],
  jsx: 'automatic',
  jsxImportSource: 'preact',
  legalComments: 'none',
  define: { 'process.env.NODE_ENV': '"production"' },
})
const css = fontCSS + styles.outputFiles[0].text
const js = app.outputFiles[0].text.replace(/<\/script/gi, '<\\/script')
const icons = 'data:image/svg+xml,' + encodeURIComponent(marks[selectedBrand])
for (const inline of [false, true]) {
  const art = {}
  for (const name of names.filter((n) => n !== 'signal')) {
    const input = sharp('../design/art/' + name + '.png')
    if (inline) input.resize(name === 'lagoon' ? 1220 : 740)
    const webp = await input.webp({ quality: inline ? 70 : 89, effort: 5 }).toBuffer()
    art[name] = 'data:image/webp;base64,' + webp.toString('base64')
  }
  const embedded = { art, marks, logos, dots, inline }
  const html = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Atoll · ${brands[selectedBrand].phrase}</title><link rel="icon" href="${icons}"><style>${css}</style></head><body class="${inline ? 'inline' : 'standalone'}"><div id="app"></div><script>window.atollAssets=${JSON.stringify(embedded)};${js}</script>${'<!--\n' + credits.replaceAll('--', '- -') + '\n-->'}</body></html>`
  const file = inline ? out + '/inline.html' : '../index.html'
  await writeFile(file, html)
  console.log(file, Math.round(Buffer.byteLength(html) / 1024) + ' KiB')
}
