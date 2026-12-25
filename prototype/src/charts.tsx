import { useId, useState } from 'preact/hooks'
import { ArrowUpRight, LineChart } from 'lucide-preact'
import { active, count, type Demo } from './model.ts'
import { ButtonGroup, useBrand, useLinks, useStudio } from './ui'

const ranges = ['15m', '1h', '24h'] as const
type Range = (typeof ranges)[number]
const minutes: Record<Range, number> = { '15m': 15, '1h': 60, '24h': 1440 }
const sampleCount = 96
function sample(i: number, index: number, range: Range) {
  const t = i + index * 43 + minutes[range] * 0.21
  const jitter = Math.sin(1971 * t) * 16401
  return (
    Math.round(
      10 *
        (17 +
          index * 2 +
          Math.sin(t * 0.16) * 2.5 +
          Math.cos(t * 0.3) * 1.4 +
          Math.cos(t * 0.078) * 3 +
          (jitter - Math.floor(jitter)) * 2.9 +
          i * 0.042),
    ) / 10
  )
}
export function metricValues(demo: Demo) {
  const n = active(demo).length
  const factor = n / 3
  return [
    Math.round(168420 * factor),
    Math.round(245610 * factor),
    Math.round(8264 * factor),
    Math.max(...active(demo).map((p) => p.ms)),
  ]
}
function Spark({ index }: { index: number }) {
  const points = Array.from({ length: 32 }, (_, i) => sample(i + 64, index, '15m'))
  const min = Math.min(...points),
    dy = Math.max(...points) - min
  const d = points
    .map((v, i) => (i ? 'L' : 'M') + (i * 3.2).toFixed(1) + ' ' + (28 - ((v - min) / dy) * 24).toFixed(1))
    .join('')
  const id = 'spark' + useId()
  return (
    <svg class="spark" viewBox="0 0 100 34" fill="none" preserveAspectRatio="none" aria-hidden="true">
      <defs>
        <linearGradient x1="0" y1="0" x2="0" y2="1" id={id}>
          <stop offset="0" stop-color="currentColor" stop-opacity=".32" />
          <stop offset="1" stop-color="currentColor" stop-opacity="0" />
        </linearGradient>
      </defs>
      <path d={d + ' L100 34H0Z'} fill={'url(#' + id + ')'} />
      <path
        d={d}
        stroke="currentColor"
        stroke-width="1.8"
        vector-effect="non-scaling-stroke"
        stroke-linejoin="round"
      />
    </svg>
  )
}
const metricNames = ['Writes / sec', 'Reads / sec', 'Subscribers', 'Max peer latency']
export function Metrics() {
  const { demo } = useStudio()
  const metrics = metricValues(demo)
  return (
    <section class="metrics" aria-label="Simulated cluster metrics">
      {metricNames.map((label, i) => (
        <div class="reading" key={label}>
          <span>{label}</span>
          <strong>
            {count(metrics[i])}
            {i === 3 && <small> ms</small>}
          </strong>
          <Spark index={i} />
        </div>
      ))}
    </section>
  )
}

const periodLabel = (range: Range, fraction: number) => {
  const minutesAgo = Math.round((1 - fraction) * minutes[range])
  if (minutesAgo === 0) return 'Now'
  return minutesAgo >= 60
    ? Math.floor(minutesAgo / 60) + 'h' + (minutesAgo % 60 ? ' ' + (minutesAgo % 60) + 'm' : '')
    : minutesAgo + 'm'
}
export function TrafficChart({ details = false }: { details?: boolean }) {
  const [range, setRange] = useState<Range>('1h')
  const [focus, setFocus] = useState<number | null>(null)
  const { demo } = useStudio()
  const { admin } = useLinks()
  const brand = useBrand()
  const code = 'chart' + useId()
  const metrics = metricValues(demo)
  const max = Math.ceil((Math.max(metrics[0], metrics[1]) * 1.45) / 40000) * 40000
  const x = (i: number) => (1000 * i) / (sampleCount - 1)
  const y = (point: number) => 200 - (200 * point) / max
  const sets = ['Writes', 'Reads'].map((name, index) => {
    const base = metrics[index]
    const series = Array.from({ length: sampleCount }, (_, i) => {
      const factor = (sample(i, index, range) - 22) * 0.029
      return i === sampleCount - 1 ? base : Math.round(base * (1 + factor))
    })
    const d = series.map((v, i) => (i ? 'L' : 'M') + x(i).toFixed(1) + ' ' + y(v).toFixed(1)).join('')
    return {
      name,
      series,
      d,
      color: index ? 'var(--aux)' : brand === 'signal' ? '#53b8ff' : 'var(--accent)',
    }
  })
  return (
    <section class="panel traffic">
      <header class="panel-top">
        <h2>Throughput</h2>
        <ButtonGroup
          label="Time range"
          items={ranges}
          change={(v) => {
            setFocus(null)
            setRange(v)
          }}
          value={range}
        />
      </header>
      <div class="chart-legend">
        {sets.map((s) => (
          <span key={s.name}>
            <i style={{ background: s.color }} />
            {s.name}
          </span>
        ))}
        <span>Ops / sec</span>
      </div>
      <div class="chart-body">
        <div class="chart-ticks">
          {[4, 3, 2, 1, 0].map((n) => (
            <span key={n}>{n ? (max * n) / 4000 + 'k' : '0'}</span>
          ))}
        </div>
        <div
          class="chart-plot"
          tabIndex={0}
          role="slider"
          aria-valuemin={0}
          aria-valuemax={sampleCount - 1}
          aria-valuenow={focus ?? sampleCount - 1}
          aria-label="Inspect historical throughput"
          aria-valuetext={sets
            .map((s) => s.name + ' ' + count(s.series[focus ?? sampleCount - 1]))
            .join(', ')}
          onKeyDown={(e) => {
            if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
              e.preventDefault()
              setFocus((f) =>
                Math.min(
                  sampleCount - 1,
                  Math.max(0, (f ?? sampleCount - 1) + (e.key === 'ArrowLeft' ? -1 : 1)),
                ),
              )
            }
            if (e.key === 'Home') setFocus(0)
            if (e.key === 'End') setFocus(sampleCount - 1)
            if (e.key === 'Escape') setFocus(null)
          }}
          onPointerMove={(e) => {
            const r = e.currentTarget.getBoundingClientRect()
            setFocus(
              Math.min(
                sampleCount - 1,
                Math.max(0, Math.round(((e.clientX - r.left) / r.width) * (sampleCount - 1))),
              ),
            )
          }}
          onFocus={() => setFocus((f) => f ?? sampleCount - 1)}
          onBlur={() => setFocus(null)}
          onPointerLeave={() => setFocus(null)}
        >
          <svg viewBox="0 0 1000 200" preserveAspectRatio="none" aria-hidden="true">
            {[0, 50, 100, 150, 200].map((n) => (
              <line
                key={n}
                x1="0"
                y1={n}
                x2="1000"
                y2={n}
                vector-effect="non-scaling-stroke"
                stroke="var(--line)"
                stroke-dasharray={n === 200 ? '' : '4 5'}
              />
            ))}
            {sets.map(({ d, color }, i) => (
              <g key={i}>
                <defs>
                  <linearGradient id={code + i} x1="0" y1="0" x2="0" y2="1">
                    <stop offset="0" stop-color={color} stop-opacity=".24" />
                    <stop offset="1" stop-color={color} stop-opacity=".01" />
                  </linearGradient>
                </defs>
                <path d={d + 'V200H0Z'} fill={'url(#' + code + i + ')'} />
                <path
                  d={d}
                  fill="none"
                  stroke={color}
                  stroke-width="2"
                  stroke-linejoin="round"
                  vector-effect="non-scaling-stroke"
                />
              </g>
            ))}
          </svg>
          {focus !== null && (
            <div class="chart-cursor" style={{ left: x(focus) / 10 + '%' }}>
              <div class={'chart-tip ' + (focus > sampleCount / 2 ? 'flip' : '')}>
                <b>
                  {periodLabel(range, focus / (sampleCount - 1))}
                  {periodLabel(range, focus / (sampleCount - 1)) === 'Now' ? '' : ' ago'}
                </b>
                {sets.map((s) => (
                  <span key={s.name}>
                    {s.name} {count(s.series[focus])}
                  </span>
                ))}
              </div>
            </div>
          )}
        </div>
      </div>
      <div class="chart-times">
        {[0, 0.25, 0.5, 0.75, 1].map((f) => (
          <span key={f}>{periodLabel(range, f)}</span>
        ))}
      </div>
      {!details && (
        <div class="chart-more">
          <button class="link" onClick={() => admin('telemetry')}>
            <LineChart size={16} />
            Telemetry <ArrowUpRight size={14} />
          </button>
        </div>
      )}
    </section>
  )
}
