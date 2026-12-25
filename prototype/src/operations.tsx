import { useState } from 'preact/hooks'
import {
  Activity,
  ArrowUpRight,
  ArchiveRestore,
  Database,
  Download,
  FileClock,
  Network,
  Plus,
  RotateCcw,
  ShieldCheck,
  SlidersHorizontal,
} from 'lucide-preact'
import { active, destinations, timeLabel, type Destination, type Log } from './model.ts'
import { PageHeading } from './navigation'
import { Select, Status, saveText, useLinks, useStudio } from './ui'
import { Metrics, TrafficChart } from './charts'

const activityTypes = {
  Placement: ShieldCheck,
  Topology: Network,
  Data: Database,
  Observability: Activity,
  Recovery: ArchiveRestore,
}
export function ActivityLog({ compact = false }: { compact?: boolean }) {
  const { demo } = useStudio()
  const { admin } = useLinks()
  const [filter, setFilter] = useState('All events')
  const entries = demo.logs.filter((log) => filter === 'All events' || log.kind === filter)
  return (
    <section class={'panel activity-log ' + (compact ? 'compact' : '')}>
      <header class="panel-top">
        <h2>{compact ? 'Recent activity' : 'Events'}</h2>
        {compact ? (
          <button class="link" onClick={() => admin('audit')}>
            View all
            <ArrowUpRight size={15} />
          </button>
        ) : (
          <div class="actions">
            <Select label="Event type" value={filter} onChange={setFilter}>
              {['All events', ...Object.keys(activityTypes)].map((k) => (
                <option key={k}>{k}</option>
              ))}
            </Select>
            <button
              class="btn"
              disabled={!entries.length}
              onClick={() =>
                saveText('atoll-audit.json', JSON.stringify(entries, null, 2), 'application/json')
              }
            >
              <Download size={16} />
              Export JSON
            </button>
          </div>
        )}
      </header>
      {!entries.length && <div class="empty">No matching activity yet. Try a different event type.</div>}
      <div class="log-entries">
        {(compact ? entries.slice(0, 4) : entries).map((entry: Log, i) => {
          const Icon = activityTypes[entry.kind]
          return (
            <div key={i} class="log-entry">
              <div class="entry-icon">
                <Icon size={17} />
              </div>
              <div>
                <strong>{entry.title}</strong>
                <small>{entry.detail}</small>
              </div>
              {!compact && <span>{entry.kind}</span>}
              <time title={new Date(entry.at).toUTCString()} dateTime={new Date(entry.at).toISOString()}>
                {timeLabel(entry.at)}
                {!compact ? ' UTC' : ''}
              </time>
            </div>
          )
        })}
      </div>
    </section>
  )
}
export function Audit() {
  return (
    <>
      <PageHeading
        title="Audit log"
        detail="Review this session’s administrative actions and sample writes. All times are UTC."
      />
      <ActivityLog />
    </>
  )
}
function Destinations() {
  const { demo, commit } = useStudio()
  const [sinks, choose] = useState(demo.sinks)
  const toggle = (d: Destination) => choose((v) => (v.includes(d) ? v.filter((x) => x !== d) : [...v, d]))
  const changed = sinks.length !== demo.sinks.length || sinks.some((d) => !demo.sinks.includes(d))
  return (
    <section class="panel exports">
      <header class="panel-top">
        <h2>OpenTelemetry</h2>
        <Activity />
      </header>
      <p class="hint">
        Choose where the demo would send metrics and traces. No external services are contacted.
      </p>
      <div class="sink-list">
        {destinations.map((d) => (
          <button
            key={d}
            class="bare sink-switch"
            role="switch"
            aria-checked={sinks.includes(d)}
            onClick={() => toggle(d)}
          >
            <span>{d}</span>
            <small>
              {d === 'Prometheus' ? 'Metrics' : d === 'Custom OTLP' ? 'Collector' : 'Metrics & traces'}
            </small>
            <span class="switch" />
          </button>
        ))}
      </div>
      <div class="panel-bottom">
        <button
          class="btn primary"
          disabled={!changed}
          onClick={() =>
            commit(
              { ...demo, sinks },
              'Observability',
              'Export settings saved',
              sinks.join(', ') || 'All destinations disabled',
            )
          }
        >
          Save destinations
        </button>
      </div>
    </section>
  )
}
function Autoscale() {
  const { demo, commit } = useStudio()
  const [threshold, set] = useState(demo.threshold)
  const matches = active(demo).filter((p) => p.cpu >= threshold)
  return (
    <section class="panel scaling">
      <header class="panel-top">
        <h2>Autoscale signal</h2>
        <SlidersHorizontal />
      </header>
      <p class="hint">
        Preview a CPU threshold for an external autoscaler. This signal does not provision resources.
      </p>
      <label class="slider">
        CPU threshold <output>{threshold}%</output>
        <input
          aria-label="CPU threshold"
          type="range"
          min={10}
          max={95}
          step={5}
          value={threshold}
          onInput={(e) => set(Number(e.currentTarget.value))}
        />
      </label>
      <div class="capacity">
        {demo.peers.map((p) => (
          <div key={p.id}>
            <strong>{p.city}</strong>
            <span>
              {p.provider} · {p.id}
            </span>
            <b>{p.paused ? '—' : p.cpu + '%'}</b>
            <Status on={!p.paused && p.cpu < threshold}>
              {p.paused ? 'Paused' : p.cpu >= threshold ? 'Scale out' : 'Steady'}
            </Status>
          </div>
        ))}
      </div>
      <div class="panel-bottom">
        <span role="status">
          {matches.length} scale-out {matches.length === 1 ? 'signal' : 'signals'}
        </span>
        <button
          class="btn primary"
          disabled={threshold === demo.threshold}
          onClick={() =>
            commit({ ...demo, threshold }, 'Observability', 'Threshold saved', 'CPU ≥ ' + threshold + '%')
          }
        >
          Save threshold
        </button>
      </div>
    </section>
  )
}
function Traces() {
  const { demo } = useStudio()
  return (
    <section class="panel traces">
      <header class="panel-top">
        <h2>Sample trace</h2>
        <span class="table-tag">orders.insert</span>
      </header>
      <div class="trace-bars">
        {['Check placement', 'Write locally', 'Commit to permitted peers', 'Notify subscribers'].map(
          (step, i) => {
            const times = [0.8, 2.2, 7.4, 1.6]
            return (
              <div key={step}>
                <span>{step}</span>
                <div>
                  <i
                    style={{
                      left: (times.slice(0, i).reduce((a, b) => a + b, 0) / 12) * 100 + '%',
                      width: (times[i] / 12) * 100 + '%',
                    }}
                  />
                </div>
                <code>{times[i]} ms</code>
              </div>
            )
          },
        )}
      </div>
      <p class="hint">
        Illustrative span timing across {active(demo).length} active peers. Only eligible peers receive the
        row.
      </p>
    </section>
  )
}
export function Telemetry() {
  return (
    <>
      <PageHeading
        title="Telemetry"
        detail="Synthetic cluster-wide readings, independent of the small orders dataset."
      />
      <Metrics />
      <div class="content-grid">
        <div class="panel-stack">
          <TrafficChart details />
          <Autoscale />
        </div>
        <div class="panel-stack">
          <Destinations />
          <Traces />
        </div>
      </div>
    </>
  )
}
export function Recovery() {
  const { demo, open } = useStudio()
  const { admin } = useLinks()
  return (
    <>
      <PageHeading
        title="Recovery"
        detail="Save and restore sample orders under your current residency rules."
      >
        <button class="btn primary" onClick={() => open({ kind: 'snapshot' })}>
          <Plus />
          Create snapshot
        </button>
      </PageHeading>
      <div class="content-grid">
        <section class="panel snapshots">
          <header class="panel-top">
            <h2>Snapshots</h2>
            <span class="table-tag">{demo.orders.length} orders now</span>
          </header>
          {demo.snapshots.map((s) => (
            <div class="snapshot-row" key={s.id}>
              <ArchiveRestore />
              <div>
                <strong>coral-prod / {String(s.id).padStart(3, '0')}</strong>
                <small>
                  {timeLabel(s.at)} UTC · {s.rows.length} orders
                </small>
              </div>
              <button class="btn compact" onClick={() => open({ kind: 'restore', id: s.id })}>
                <RotateCcw size={15} />
                Restore
              </button>
            </div>
          ))}
        </section>
        <section class="panel stream-help">
          <FileClock size={26} />
          <h2>What changes?</h2>
          <p>
            A restore replaces the demo orders. Current peers, policies, telemetry settings and the audit
            log stay in place. Newer orders disappear from the client view.
          </p>
          <button class="link" onClick={() => admin('audit')}>
            Review audit log
            <ArrowUpRight size={15} />
          </button>
        </section>
      </div>
    </>
  )
}
