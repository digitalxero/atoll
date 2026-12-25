import { useState } from 'preact/hooks'
import { Archive, CheckCircle2, ChevronDown, Download, HardDrive, Search, ShieldCheck } from 'lucide-preact'
import {
  bytes,
  CopyButton,
  Dialog,
  ErrorBox,
  Heading,
  number,
  pretty,
  problem,
  rates,
  Spark,
  Tables,
  usePeer,
  type Client,
} from './common'

export function Telemetry() {
  const { status, history } = usePeer()
  const [filter, find] = useState('')
  const [metric, select] = useState('atoll.rows.written')
  const points =
    metric === 'atoll.rows.written' || metric === 'atoll.transactions.committed'
      ? rates(history, metric)
      : history.map((s) => s.data[metric] ?? 0)
  const current = status.metrics
  const metrics = Object.keys(current).filter((k) => k.includes(filter.trim().toLowerCase()))
  const views: Record<string, string> = {
    'atoll.rows.written': 'Rows applied / s',
    'atoll.transactions.committed': 'Transactions / s',
    'atoll.queue.depth': 'Queue depth',
    'atoll.raft.lag': 'Maximum follower lag',
    'atoll.connections': 'Connections',
  }
  return (
    <>
      <Heading
        title="Telemetry"
        description={'Live samples from ' + status.node.name + ' · every 2 seconds'}
      >
        <span class="badge">OTLP {status.otlp ? 'configured' : 'off'}</span>
      </Heading>
      <div class="split">
        <article class="panel">
          <div class="bar">
            <h2>Last 60 samples</h2>
            <select
              aria-label="Chart metric"
              value={metric}
              onChange={(e) => select(e.currentTarget.value)}
            >
              {Object.entries(views).map(([key, v]) => (
                <option value={key}>{v}</option>
              ))}
            </select>
          </div>
          <div class="reading">
            {points.length ? number(points.at(-1)!) : '…'} <small>{views[metric]}</small>
          </div>
          <Spark points={points} title={views[metric]} />
          <p class="hint">Peak {number(Math.max(0, ...points))} · Samples are held in this browser tab.</p>
        </article>
        <article class="panel">
          <h2>Capacity</h2>
          <ul class="lines">
            <li>
              <span>Fullest group</span>
              <strong>{number(current['atoll.data.max.ratio'] * 100)}%</strong>
            </li>
            <li>
              <span>Resident memory</span>
              <strong>
                {current['atoll.process.memory.bytes'] === undefined
                  ? 'Unavailable'
                  : bytes(current['atoll.process.memory.bytes'])}
              </strong>
            </li>
            <li>
              <span>Storage files</span>
              <strong>{bytes(current['atoll.storage.used.bytes'])}</strong>
            </li>
            <li>
              <span>Free disk space</span>
              <strong>
                {current['atoll.storage.free.bytes'] === undefined
                  ? 'Unavailable'
                  : bytes(current['atoll.storage.free.bytes'])}
              </strong>
            </li>
            <li>
              <span>Connections</span>
              <strong>
                {number(current['atoll.connections'])} / {number(current['atoll.connections.limit'])}
              </strong>
            </li>
          </ul>
        </article>
      </div>
      <section class="panel">
        <div class="bar">
          <h2>Peer metrics</h2>
          <label class="search">
            <Search />
            <input
              type="search"
              placeholder="Filter metrics"
              aria-label="Filter metrics"
              value={filter}
              onInput={(e) => find(e.currentTarget.value)}
            />
          </label>
        </div>
        <ul class="lines">
          {metrics.map((k) => (
            <li>
              <code>{k}</code>
              <strong>{number(current[k])}</strong>
            </li>
          ))}
        </ul>
        {!metrics.length && <p class="empty">No matching metrics.</p>}
      </section>
      <details class="panel">
        <summary>
          Export and autoscaling <ChevronDown />
        </summary>
        <p>
          Send OTLP metrics and traces to your collector with <code>OTEL_EXPORTER_OTLP_ENDPOINT</code>.
          Scrape Prometheus over HTTPS using a metrics token and the cluster CA.
        </p>
        <div class="bar">
          <code>{location.origin}/metrics</code>
          <CopyButton text={location.origin + '/metrics'} title="Copy endpoint" />
        </div>
      </details>
    </>
  )
}

type Digests = Awaited<ReturnType<Client['checksums']>>
type Report = Digests & { cluster: string; peer: string; table: string }

function compareReports(current: Report, text: string): string {
  if (!text.trim()) return ''
  let other: Report
  try {
    other = JSON.parse(text)
  } catch {
    return 'Paste a complete checksum report.'
  }
  if (
    other?.cluster !== current.cluster ||
    other?.table !== current.table ||
    other?.algorithm !== current.algorithm
  ) {
    return 'Choose a report for the same cluster, table and algorithm.'
  }
  if (
    !Array.isArray(other.groups) ||
    other.groups.some(
      (g) =>
        !Number.isSafeInteger(g?.group) ||
        !Number.isSafeInteger(g?.revision) ||
        !Number.isSafeInteger(g?.rows) ||
        typeof g?.sha256 !== 'string' ||
        !/^[a-f0-9]{64}$/.test(g.sha256),
    ) ||
    new Set(other.groups.map((g) => g.group)).size !== other.groups.length
  ) {
    return 'The report contains invalid group data.'
  }
  const matching: number[] = []
  const changed: number[] = []
  const failed: number[] = []
  for (const group of current.groups) {
    const row = other.groups.find((g) => g.group === group.group)
    if (!row) continue
    if (row.revision !== group.revision) changed.push(group.group)
    else if (row.rows !== group.rows || row.sha256 !== group.sha256) failed.push(group.group)
    else matching.push(group.group)
  }
  const summary = [
    failed.length && 'Checksum mismatch in groups ' + failed.join(', ') + '.',
    changed.length &&
      'Different revisions in groups ' + changed.join(', ') + '. Pause writes and recalculate.',
    matching.length && 'Matching checksums for groups ' + matching.join(', ') + '.',
  ].filter(Boolean)
  return summary.join(' ') || 'No groups in common.'
}

function Integrity({ name }: { name: string }) {
  const { client, status } = usePeer()
  const [report, setReport] = useState<Report>()
  const [reference, paste] = useState('')
  const [error, fail] = useState('')
  const [busy, wait] = useState(false)
  const calculate = async () => {
    wait(true)
    fail('')
    setReport(undefined)
    try {
      const data = await client.checksums(name)
      setReport({ cluster: status.cluster, peer: status.node.name, table: name, ...data })
    } catch (e) {
      fail(problem(e))
    } finally {
      wait(false)
    }
  }
  return (
    <article class="panel">
      <div class="bar">
        <h2>Compare replicas</h2>
        <Tables />
      </div>
      <p>Calculate SHA-256 for the rows in each local group. A large table may take a while.</p>
      <div class="bar">
        <button class="secondary" disabled={busy || status.role !== 'admin'} onClick={calculate}>
          {busy ? 'Calculating…' : 'Calculate checksums'}
        </button>
        {report && <CopyButton text={pretty(report)} title="Copy checksum report" />}
      </div>
      <ErrorBox text={error} />
      {report && (
        <>
          <p class="hint">
            {report.peer} · {report.table} · {report.algorithm}
          </p>
          <div class="table-wrap" role="region" aria-label="Row checksums" tabIndex={0}>
            <table>
              <thead>
                <tr>
                  <th>Group</th>
                  <th>Revision</th>
                  <th>Rows</th>
                  <th>SHA-256</th>
                </tr>
              </thead>
              <tbody>
                {report.groups.map((g) => (
                  <tr key={g.group}>
                    <td>{g.group}</td>
                    <td>{number(g.revision)}</td>
                    <td>{number(g.rows)}</td>
                    <td>
                      <code>{g.sha256}</code>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <p>
            Paste the report from another eligible peer. Only shared groups at the same revision are
            compared. The report stays in this tab.
          </p>
          <label>
            Comparison report
            <textarea
              rows={3}
              maxLength={48000}
              spellcheck={false}
              value={reference}
              onInput={(e) => paste(e.currentTarget.value)}
            />
          </label>
          <p role="status">{compareReports(report, reference)}</p>
        </>
      )}
    </article>
  )
}

export function Recovery() {
  const { status, client, refresh, toast, table } = usePeer()
  const [action, choose] = useState<'backup' | 'checkpoint'>()
  const [busy, wait] = useState(false)
  const [error, fail] = useState('')
  const [manifest, saved] = useState<Awaited<ReturnType<Client['backup']>>>()
  const admin = status.role === 'admin'
  const run = async () => {
    wait(true)
    fail('')
    try {
      if (action === 'backup') {
        saved(await client.backup())
        toast('Backup saved on this peer.')
      } else {
        await client.checkpoint()
        toast('Local checkpoints persisted.')
      }
      refresh()
      choose(undefined)
    } catch (e) {
      fail(problem(e))
    } finally {
      wait(false)
    }
  }
  return (
    <>
      <Heading
        title="Recovery"
        description={
          'Manage the ' + status.groups.length + ' replication groups hosted on ' + status.node.name + '.'
        }
      />
      {!admin && (
        <p class="placement-note">
          <ShieldCheck />
          Only an administrator can start a backup, checkpoint or checksum calculation.
        </p>
      )}
      <div class="split equal">
        <article class="panel operation">
          <span class="medallion">
            <Archive />
          </span>
          <h2>Back up local data</h2>
          <p>
            Save a separate archive for every group on this peer. Pause writers first if you need a
            consistent cut across groups.
          </p>
          <button class="primary" disabled={!admin} onClick={() => choose('backup')}>
            Create backup
          </button>
        </article>
        <article class="panel operation">
          <span class="medallion mint">
            <HardDrive />
          </span>
          <h2>Checkpoint this peer</h2>
          <p>
            Persist the applied state and compact the local log. Checkpoints help peers catch up and stay on
            this disk.
          </p>
          <button class="secondary" disabled={!admin} onClick={() => choose('checkpoint')}>
            Create checkpoint
          </button>
        </article>
      </div>
      {manifest && (
        <article class="panel">
          <div class="bar">
            <h2 class="state yes">
              <CheckCircle2 />
              Backup created
            </h2>
            <CopyButton title="Copy manifest" text={pretty(manifest)} />
          </div>
          <p>On this server, relative to the peer directory</p>
          <code>backups/{manifest.backup}/manifest.json</code>
          <pre tabIndex={0}>{pretty(manifest)}</pre>
          <p class="hint">
            Copy the manifest and the matching archives to trusted storage in their allowed locations. The
            archives contain plaintext rows.
          </p>
        </article>
      )}
      {table && <Integrity key={table.name} name={table.name} />}
      <article class="panel">
        <div class="bar">
          <h2>Local storage</h2>
          <span class="badge">TLS · {status.tls_phase}</span>
        </div>
        <div class="table-wrap" role="region" aria-label="Checkpoint progress" tabIndex={0}>
          <table>
            <thead>
              <tr>
                <th>Group</th>
                <th>Checkpoint index</th>
                <th>Applied index</th>
                <th>Log</th>
                <th>Data budget</th>
              </tr>
            </thead>
            <tbody>
              {status.groups.map((g) => (
                <tr>
                  <td>{g.id}</td>
                  <td>{number(g.checkpoint)}</td>
                  <td>{number(g.applied)}</td>
                  <td>{bytes(g.log_bytes)}</td>
                  <td>
                    {bytes(g.data_bytes)} / {bytes(g.data_limit)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </article>
      <details class="panel">
        <summary>
          <Download />
          Restore to a new cluster <ChevronDown />
        </summary>
        <p>
          Collect one manifest entry for every group. Initialize fresh peer directories with the original
          topology and distribute the archives only to approved voters.
        </p>
        <pre tabIndex={0}>
          atoll init --spec topology.toml --dir restored --restore-manifest manifest.json{'\n'}atoll --home
          restored/node-{status.node.id} restore --from ./local-archives
        </pre>
        <p>
          Repeat the second command on each peer before starting it. Verify the restored data before routing
          client traffic. Use the new credentials and CA.
        </p>
      </details>
      {action && (
        <Dialog
          title={action === 'backup' ? 'Create a backup?' : 'Checkpoint this peer?'}
          close={() => {
            if (!busy) {
              choose(undefined)
              fail('')
            }
          }}
        >
          <p>
            {action === 'backup'
              ? 'This writes plaintext archives to the local peer directory. Keep the files inside their allowed locations.'
              : 'This saves the current state and compacts the replicated logs on this peer. Requests may slow while the checkpoint is written.'}
          </p>
          <ErrorBox text={error} />
          <div class="actions">
            <button
              class="subtle"
              disabled={busy}
              onClick={() => {
                choose(undefined)
                fail('')
              }}
            >
              Cancel
            </button>
            <button class="primary" disabled={busy} onClick={run}>
              {busy ? 'Working…' : 'Confirm ' + action}
            </button>
          </div>
        </Dialog>
      )}
    </>
  )
}
