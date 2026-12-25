// Render the performance guide from the published JSON. Fail the build if
// the Markdown summary and the reports that support it disagree.
import { readFile } from 'node:fs/promises'
import { strict as assert } from 'node:assert'

const workloads = [
  ['Single insert', ['single', 'single2', 'single3']],
  ['Pipelined inserts', ['insert', 'insert2', 'insert3']],
  ['Steady upserts', ['steady']],
  ['Upserts with delivery', ['live']],
]
const fmt = new Intl.NumberFormat('en-US', { maximumFractionDigits: 0 })
const median = (values) => values.toSorted((a, b) => a - b)[Math.floor(values.length / 2)]

export async function measurements(text, md, revision) {
  const folder = text.match(/\.\.\/(benchmarks\/v[0-9.]+-preview\.\d+)\/README\.md/)?.[1]
  assert(folder, 'Missing performance reports')
  const summary = text.match(/^\| Workload \| Writes\/s .*\n(?:\|.+\|\n)+/m)?.[0]
  assert(summary, 'Missing throughput table')
  const data = []
  for (const [label, files] of workloads) {
    const trials = []
    for (const file of files) {
      const path = `${folder}/${file}.json`
      const report = JSON.parse(await readFile('../' + path, 'utf8'))
      const { commits, seconds, transactions_per_second: rate } = report
      assert(Number.isFinite(rate) && rate > 0 && Math.abs(rate - commits / seconds) < 0.001)
      const latency = report.round_milliseconds ?? report.request_milliseconds
      const href = `https://gitlab.com/digitalxero/atoll/-/blob/${revision}/${path}`
      trials.push({ commits, seconds, rate, latency, href })
    }
    const rates = trials.map((t) => t.rate)
    const rate = median(rates)
    const range =
      files.length > 1
        ? `${fmt.format(Math.min(...rates))} to ${fmt.format(Math.max(...rates))}`
        : 'One run'
    const p95 = median(trials.map((t) => t.latency.p95)).toFixed(2)
    assert(
      summary.includes(`| ${label} | ${fmt.format(rate)} | ${range} | ${p95} ms |`),
      'Check the guide against the reports for ' + label,
    )
    data.push({ label, rate, range, p95, trials })
  }

  const target = 300000
  const limit = Math.ceil(Math.max(target + 1, ...data.map((d) => d.rate)) / 100000) * 100000
  const percent = (value) => ((value * 100) / limit).toFixed(4) + '%'
  const rows = data
    .map(({ label, rate, range, p95, trials }) => {
      const links = trials
        .map(
          ({ commits, seconds, rate, latency, href }, i) => `
      <li><a href="${href}">Run ${i + 1} · JSON</a>
      <span>${fmt.format(commits)} writes in ${seconds.toFixed(3)} s · ${fmt.format(rate)}/s</span>
      <span>p50 ${latency.p50.toFixed(2)} · p95 ${latency.p95.toFixed(2)} · p99 ${latency.p99.toFixed(2)} ms</span></li>`,
        )
        .join('')
      return `<details>
      <summary><span class="run-label">${label}</span><strong>${fmt.format(rate)}/s</strong>
        <svg aria-hidden="true" width="100%" height="20">
          <rect x="0" y="3" width="100%" height="14" rx="3" class="rail"/>
          <rect x="0" y="3" width="${percent(rate)}" height="14" rx="3" class="pace"/>
          <line x1="${percent(target)}" x2="${percent(target)}" y1="0" y2="20" stroke="currentColor" stroke-dasharray="3 2" stroke-width="2"/>
        </svg>
        <span class="run-range">${range}${trials.length > 1 ? ' writes/s' : ''}</span><span class="run-p95">p95 ${p95} ms</span>
      </summary>
      <ol>${links}</ol></details>`
    })
    .join('')
  const figure = `<figure class="measurements">
    <figcaption><b>Committed writes per second</b> <span>Dashed line at 300,000/s</span></figcaption>
    ${rows}
    <small>Open a workload for individual runs and request latencies.</small>
  </figure>`
  const html = md.render(text)
  const original = md.render(summary)
  assert(html.includes(original), 'Missing rendered throughput table')
  return html.replace(original, figure)
}
