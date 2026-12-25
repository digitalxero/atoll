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

export function Recovery() {
  const { status, client, refresh, toast } = usePeer()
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
          Only an administrator can start a backup or checkpoint.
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
      <article class="panel">
        <h2>Local storage</h2>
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
