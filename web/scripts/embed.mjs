// The Rust binary includes this exact bundle. Building a source checkout with
// Cargo alone must work, so CI independently regenerates it and checks bytes.
import { build } from 'esbuild'
import { readFile, writeFile, mkdir } from 'node:fs/promises'
import assert from 'node:assert/strict'

const check = process.argv.includes('--check')
const emit = async (path, content) => {
  if (check) {
    const current = await readFile(path, 'utf8')
    assert.ok(current === content, path + ' has drifted. Run npm --prefix web run console')
  } else await writeFile(path, content)
}
await mkdir('embedded', { recursive: true })
const output = await build({
  entryPoints: ['src/console.tsx'],
  bundle: true,
  write: false,
  format: 'esm',
  target: 'es2022',
  jsx: 'automatic',
  jsxImportSource: 'preact',
  minify: true,
  legalComments: 'none',
  banner: { js: '// Generated from web/src/console.tsx. See /licenses.txt for notices.' },
})
await emit('embedded/console.js', output.outputFiles[0].text)
let fonts = '/* Embedded under the SIL OFL. See /licenses.txt for notices. */\n'
const credits = ['lucide-preact', 'preact']
for (const [family, pkg, file, weight] of [
  [
    'Bricolage Grotesque',
    '@fontsource-variable/bricolage-grotesque',
    'bricolage-grotesque-latin-standard-normal.woff2',
    '200 800',
  ],
  ['IBM Plex Mono', '@fontsource/ibm-plex-mono', 'ibm-plex-mono-latin-400-normal.woff2', '400'],
]) {
  const content = await readFile('node_modules/' + pkg + '/files/' + file)
  fonts +=
    '@font-face{font-family:"' +
    family +
    '";src:url(data:font/woff2;base64,' +
    content.toString('base64') +
    ') format("woff2");font-weight:' +
    weight +
    ';font-display:swap}\n'
  credits.push(pkg)
}
await emit('embedded/fonts.css', fonts)
let notices = 'Atoll · Reef\n' + (await readFile('../LICENSE', 'utf8'))
for (const pkg of credits)
  notices += '\n' + pkg + '\n' + (await readFile('node_modules/' + pkg + '/LICENSE', 'utf8')) + '\n'
await emit('embedded/licenses.txt', notices.replace(/[ \t]+$/gm, '').trimEnd() + '\n')
