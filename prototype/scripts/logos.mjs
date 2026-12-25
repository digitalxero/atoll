import { openSync } from 'fontkit'
import { mkdir, writeFile } from 'node:fs/promises'

// Outline the chosen optical size and spacing once. An exported SVG is independent
// of local fonts and uses exactly the same geometry as the in-app wordmark.
const specs = {
  lagoon: {
    font: 'dm-sans',
    text: 'Atoll',
    weight: 710,
    size: 36,
    spacing: -0.035,
    height: 42,
    gap: 13,
    ink: '#052F36',
  },
  signal: {
    font: 'space-grotesk',
    text: 'atoll',
    weight: 630,
    size: 32,
    spacing: -0.047,
    height: 38,
    gap: 10,
    ink: '#060919',
  },
  reef: {
    font: 'bricolage-grotesque',
    text: 'atoll',
    weight: 800,
    size: 40,
    spacing: -0.025,
    height: 41,
    gap: 11,
    ink: '#31213F',
  },
  meridian: {
    font: 'newsreader',
    text: 'Atoll',
    weight: 560,
    size: 36,
    spacing: -0.031,
    height: 48,
    gap: 14,
    ink: '#212124',
  },
}
const round = (v) => Number(v.toFixed(4))
function compose(mark, { font, text, weight, size, spacing, height, gap, ink }) {
  const variant = font === 'space-grotesk' ? 'wght' : 'standard'
  const source = openSync(
    'node_modules/@fontsource-variable/' + font + '/files/' + font + '-latin-' + variant + '-normal.woff2',
  )
  const instance = source.getVariation({ wght: weight, opsz: size })
  const shaped = instance.layout(text)
  const { minX, minY, maxX, maxY } = shaped.bbox
  const scale = height / (maxY - minY)
  const track = spacing * instance.unitsPerEm
  const width = 64 + gap + (maxX - minX + track * (shaped.glyphs.length - 1)) * scale
  let position = -minX
  const paths = shaped.glyphs.map((glyph, i) => {
    const metrics = shaped.positions[i]
    const offset = round(position + metrics.xOffset)
    position += metrics.xAdvance + track
    return (
      '    <path transform="translate(' +
      offset +
      ' ' +
      metrics.yOffset +
      ')" d="' +
      glyph.path.toSVG() +
      '"/>'
    )
  })
  const base = 32 + height / 2 + minY * scale
  const symbol = mark.replace(/<svg[^>]+viewBox="[^"]+"/, '<g data-part="symbol"').replace('</svg>', '</g>')
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-1 -1 ${Math.ceil(width) + 2} 66">
  <title>Atoll</title>
  ${symbol}
  <g data-part="word" fill="${ink}" transform="translate(${64 + gap} ${round(base)}) scale(${round(scale)} ${round(-scale)})">
${paths.join('\n')}
  </g>
</svg>`
}

export async function makeLogos(marks) {
  const logos = {}
  await mkdir('../design/logos', { recursive: true })
  for (const [id, mark] of Object.entries(marks)) {
    logos[id] = compose(mark, specs[id])
    await writeFile('../design/logos/' + id + '.svg', logos[id] + '\n')
  }
  return logos
}
