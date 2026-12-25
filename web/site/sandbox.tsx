// This entry point is only bundled into GitLab Pages. It has no data
// transport or token inputs. The same Shell runs on a peer with a real SDK.
import { render } from 'preact'
import { useState } from 'preact/hooks'
import { Plus, RotateCcw, ArrowLeft, ArchiveRestore } from 'lucide-preact'
import { Shell } from '../src/console'
import { AtollError, type PeerClient, type Peer, type Table, type Status, type Row } from '../src/common'
import type { Change, Mode, StreamOptions, WriteOptions } from '../../clients/typescript/src/index'

const peers: Peer[] = [
  ['oregon', 'aws', 'us-west-2'],
  ['frankfurt', 'gcp', 'europe-west3'],
  ['tokyo', 'azure', 'japaneast'],
].map(([name, provider, region], i) => ({
  id: i + 1,
  name,
  provider,
  region,
  host: name + '.example',
  pg: 7432 + i * 100,
  api: 7443 + i * 100,
  raft: 7450 + i * 100,
  client_networks: [],
}))
const schema: Table = {
  name: 'orders',
  primary_key: ['customer_id', 'id'],
  shard_by: null,
  shards: 1,
  columns: ['customer_id', 'id', 'market', 'total', 'status'].map((name, i) => ({
    name,
    type: i === 1 ? 'bigint' : i === 3 ? 'numeric' : 'text',
    nullable: i >= 2,
    default: null,
  })),
  exclude: [{ field: 'customer_id', equals: 'x', providers: ['aws'], regions: [], peers: [] }],
}

type Event = Extract<Change, { kind: 'change' }>
const group = (row: Row) => (row.customer_id === 'x' ? 2 : 1)
const voters = (id: number) => (id === 2 ? [2, 3] : [1, 2, 3])
const includes = (id: number, node: number) => voters(id).includes(node)
const order = (customer_id: string, id: string, market: string, total: string, status: string): Row => ({
  customer_id,
  id,
  market,
  total,
  status,
})
function seed() {
  return {
    rows: [
      order('x', '1031', 'Helsinki', '42.50', 'Packed'),
      order('x', '1032', 'Berlin', '118.00', 'Shipped'),
      order('x', '1033', 'Osaka', '74.20', 'Delivered'),
      order('coral', '1034', 'Portland', '34.00', 'Shipped'),
      order('kelp', '1035', 'Tokyo', '216.20', 'Packed'),
      order('coral', '1036', 'Vancouver', '68.40', 'Received'),
      order('tide', '1037', 'Lisbon', '87.00', 'Delivered'),
    ],
    events: [] as Event[],
    leaders: [0, 1, 2],
    checkpoints: [0, 0, 0],
    revision: [0, 4, 3],
    subscriptions: 0,
    nextId: 1038,
    start: Date.now(),
    broadcast: new EventTarget(),
    backup: undefined as { rows: Row[]; groups: number[] } | undefined,
  }
}
let state = seed()

function match(row: Row, filter: Row) {
  return Object.entries(filter).every(([k, v]) =>
    v === null ? row[k] === null : String(row[k]) === String(v),
  )
}

function describe(node: Peer, role: Status['role']): Status {
  const groups = state.revision
    .slice(1)
    .map((revision, i) => {
      const id = i + 1
      const rows = state.rows.filter((row) => group(row) === id).length
      return {
        id,
        voters: voters(id),
        leader: state.leaders[id],
        term: 1,
        committed: revision,
        applied: revision,
        checkpoint: state.checkpoints[id],
        log_bytes: (revision - state.checkpoints[id]) * 242,
        revision,
        rows,
        data_bytes: rows * 126,
        data_limit: 671088640,
        rows_written: revision,
        transactions: revision,
        queue: 0,
        pending: 0,
        subscriptions: state.subscriptions,
        elections: 1,
        replication_lag: {},
      }
    })
    .filter((g) => g.voters.includes(node.id))
  const written = groups.reduce((sum, g) => sum + g.rows_written, 0)
  const rows = groups.reduce((sum, g) => sum + g.rows, 0)
  return {
    node,
    role,
    cluster: 'reef-sandbox',
    ready: true,
    version: 'demo',
    otlp: false,
    tls_phase: 'steady',
    peers,
    groups,
    metrics: {
      'atoll.connections': 1 + state.subscriptions,
      'atoll.connections.limit': 512,
      'atoll.raft.groups': groups.length,
      'atoll.raft.leaders': groups.filter((g) => g.leader === node.id).length,
      'atoll.raft.lag': 0,
      'atoll.raft.unavailable': 0,
      'atoll.pending': 0,
      'atoll.queue.depth': 0,
      'atoll.rows': rows,
      'atoll.rows.written': written,
      'atoll.subscriptions': state.subscriptions * groups.length,
      'atoll.transactions.committed': written,
      'atoll.data.max.ratio': Math.max(...groups.map((g) => g.data_bytes / g.data_limit)),
      'atoll.process.memory.bytes': 32385024 + rows * 126,
      'atoll.storage.free.bytes': 65972387840 - rows * 126,
      'atoll.storage.used.bytes': 4272284 + rows * 126,
      'atoll.uptime.seconds': Math.floor((Date.now() - state.start) / 1000),
    },
  }
}

// The sandbox offers a small, explicit read-only grammar. No input becomes JS.
function query(sql: string, params: readonly unknown[], visible: Row[]) {
  const clean = sql.trim().replace(/;\s*$/, '')
  if (/^select\s+1$/i.test(clean))
    return { columns: [{ name: '?column?', kind: 'integer' }], rows: [[1]], tag: 'SELECT 1', affected: 1 }
  const selection =
    /^select\s+(\*|count\(\*\)|[a-z_,\s]+?)\s+from\s+orders(?:\s+where\s+(customer_id|id|status|market)\s*=\s*(?:'([^']*)'|(\d+)|(\$1)))?(?:\s+order\s+by\s+(id|customer_id|status|market)(?:\s+(asc|desc))?)?(?:\s+limit\s+(\d+))?$/i.exec(
      clean,
    )
  if (!selection)
    throw new Error(
      'The demo understands SELECT on orders with a simple WHERE, ORDER BY or LIMIT. Use Tables to edit rows.',
    )
  const [, projection, predicate, value, num, bound, key, direction, limit] = selection
  if (bound && !params.length) throw new Error('Add the first bind parameter.')
  const selected = visible.filter(
    (r) => !predicate || match(r, { [predicate.toLowerCase()]: value ?? num ?? params[0] }),
  )
  if (key)
    selected.sort(
      (a, b) =>
        String(a[key.toLowerCase()]).localeCompare(String(b[key.toLowerCase()]), 'en', { numeric: true }) *
        (direction?.toLowerCase() === 'desc' ? -1 : 1),
    )
  const count = projection.toLowerCase() === 'count(*)'
  const names =
    projection === '*'
      ? schema.columns.map((c) => c.name)
      : projection
          .toLowerCase()
          .split(',')
          .map((s) => s.trim())
  const columns = count
    ? [{ name: 'count', kind: 'bigint' }]
    : names.map((name) => {
        const col = schema.columns.find((c) => c.name === name)
        if (!col) throw new Error('Choose a column from orders.')
        return { name, kind: col.type }
      })
  const rows = (count ? [[String(selected.length)]] : selected.map((r) => names.map((n) => r[n]))).slice(
    0,
    limit === undefined ? selected.length + 1 : Number(limit),
  )
  return { columns, rows, tag: 'SELECT ' + rows.length, affected: rows.length }
}

function simulation(node: Peer, role: Status['role']): PeerClient {
  const visible = () => state.rows.filter((r) => includes(group(r), node.id))
  const groups = voters(2).includes(node.id) ? [1, 2] : [1]
  const admin = () => {
    if (role !== 'admin') throw new Error('Switch to admin to try this operation.')
  }
  return {
    async status() {
      return describe(node, role)
    },
    async tables() {
      return { tables: [{ schema, local_groups: groups }] }
    },
    async placement(_table, values) {
      const id = group(values)
      return { group: id, voters: voters(id), local: includes(id, node.id) }
    },
    async scan<T>(_table: string, filter: Row = {}, limit = 1000) {
      for (const key in filter)
        if (!schema.columns.some((c) => c.name === key)) throw new Error('Unknown filter field')
      const rows = visible().filter((r) => match(r, filter))
      return {
        rows: rows.slice(0, limit) as T[],
        truncated: rows.length > limit,
        cursor: String(state.events.length),
        revisions: Object.fromEntries(groups.map((id) => [id, state.revision[id]])),
      }
    },
    async sql(text, params = []) {
      return query(text, params, visible())
    },
    async write<T extends object>(
      table: string,
      mode: Mode,
      rows: readonly T[],
      options: WriteOptions = {},
    ) {
      if (role === 'reader') throw new Error('Read-only role.')
      if (rows.length !== 1) throw new Error('Try editing one demo row at a time.')
      const row = rows[0] as Row
      if (typeof row.customer_id !== 'string' || !row.customer_id.trim() || !/^-?\d+$/.test(String(row.id)))
        throw new Error('Choose a customer ID and integer order ID.')
      if (Object.keys(row).some((k) => !schema.columns.some((c) => c.name === k)))
        throw new Error('Unknown field in order.')
      const id = group(row)
      if (!includes(id, node.id)) throw new Error('This peer cannot store this row.')
      if (options.expect !== undefined && options.expect !== state.revision[id])
        throw new AtollError('40001', 'A demo order changed. Refresh the table and try again.', 409)
      const pos = state.rows.findIndex((r) => r.customer_id === row.customer_id && r.id === String(row.id))
      if (mode === 'insert' && pos >= 0) throw new AtollError('23505', 'Order already exists.', 409)
      if ((mode === 'update' || mode === 'delete') && pos < 0) throw new Error('Order no longer exists.')
      const saved = Object.fromEntries(
        schema.columns.map((c) => [c.name, c.name === 'id' ? String(row.id) : (row[c.name] ?? null)]),
      )
      if (mode === 'delete') state.rows.splice(pos, 1)
      else if (pos >= 0) state.rows[pos] = saved
      else state.rows.push(saved)
      const request_id = options.requestId ?? crypto.randomUUID()
      const index = ++state.revision[id]
      state.events.push({
        kind: 'change',
        request_id,
        table,
        group: id,
        index,
        cursor: String(state.events.length + 1),
        changes: [{ table, mode, rows: [mode === 'delete' ? row : saved] }],
      })
      state.broadcast.dispatchEvent(new globalThis.Event('change'))
      return { id: request_id, index, group: id, affected: 1 }
    },
    async *changes<T>(table: string, options: StreamOptions = {}): AsyncGenerator<Change<T>, void> {
      const store = state
      const { signal, filter = {} } = options
      if (Object.keys(filter).some((key) => !schema.primary_key.includes(key) || filter[key] == null)) {
        throw new Error('Choose a primary key and a value.')
      }
      if (filter.customer_id === 'x' && !includes(2, node.id)) {
        throw new Error('This peer cannot serve this customer.')
      }
      let index = Number(options.cursor ?? store.events.length)
      store.subscriptions++
      try {
        if (options.snapshot)
          for (const id of groups) {
            const rows = visible().filter((r) => group(r) === id && match(r, filter))
            if (rows.length) yield { table, kind: 'snapshot', group: id, rows: rows as T[] }
          }
        let first = true
        while (!signal?.aborted) {
          while (index < store.events.length) {
            const event = store.events[index++]
            if (groups.includes(event.group) && match(event.changes[0].rows[0], filter))
              yield event as Change<T>
          }
          if (first) {
            first = false
            yield { table, kind: 'ready', cursor: String(index) }
            continue
          }
          await new Promise<void>((resolve) => {
            const wake = () => {
              signal?.removeEventListener('abort', wake)
              store.broadcast.removeEventListener('change', wake)
              resolve()
            }
            signal?.addEventListener('abort', wake, { once: true })
            store.broadcast.addEventListener('change', wake, { once: true })
          })
        }
      } finally {
        store.subscriptions--
      }
    },
    async transfer(group, target) {
      admin()
      if (!voters(group).includes(target)) throw new Error('Choose an eligible voter.')
      state.leaders[group] = target
      return { requested: true }
    },
    async checkpoint() {
      admin()
      for (const id of groups) state.checkpoints[id] = state.revision[id]
      return { checkpoints: Object.fromEntries(groups.map((id) => [id, state.revision[id]])) }
    },
    async checksums(table, selected = []) {
      admin()
      if (table !== schema.name || selected.some((id) => !groups.includes(id))) {
        throw new Error('Choose a local group and table.')
      }
      const rows = visible()
      return {
        algorithm: 'demo-sha256',
        groups: await Promise.all(
          (selected.length ? selected : groups).map(async (id) => {
            const subset = rows.filter((r) => group(r) === id)
            const revision = state.revision[id]
            const data = new TextEncoder().encode(JSON.stringify(subset))
            const hash = await crypto.subtle.digest('SHA-256', data)
            const sha256 = Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, '0')).join('')
            return { group: id, sha256, rows: subset.length, revision }
          }),
        ),
      }
    },
    async backup() {
      admin()
      const saved = structuredClone(visible())
      state.backup = { rows: saved, groups }
      const details = await Promise.all(
        groups.map(async (id) => {
          const rows = saved.filter((r) => group(r) === id)
          const data = new TextEncoder().encode(JSON.stringify(rows))
          const hash = await crypto.subtle.digest('SHA-256', data)
          const sha256 = Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, '0')).join('')
          return { group: id, sha256, bytes: data.length, rows: rows.length, revision: state.revision[id] }
        }),
      )
      return { backup: 'demo-' + crypto.randomUUID(), groups: details }
    },
  }
}

function connect(peerId: number, role: Status['role']) {
  const peer = peers[peerId - 1]
  return { client: simulation(peer, role), status: describe(peer, role), key: crypto.randomUUID() }
}
function Demo() {
  const [session, setSession] = useState(() => connect(2, 'admin'))
  const [message, announce] = useState('Sample data · Reload to reset')
  const { node, role } = session.status
  function switchTo(id: number, access: Status['role']) {
    setSession(connect(id, access))
    announce('Sample data · Reload to reset')
  }
  return (
    <>
      <section aria-label="Demo controls" class="demo-bar">
        <a href="../index.html">
          <ArrowLeft />
          Atoll
        </a>
        <div class="demo-title">
          <strong>Console demo</strong>
          <span role="status">{message}</span>
        </div>
        <div class="demo-tools">
          <select
            aria-label="Demo peer"
            value={node.id}
            onChange={(e) => switchTo(Number(e.currentTarget.value), role)}
          >
            <option value="1">Oregon · AWS</option>
            <option value="2">Frankfurt · GCP</option>
            <option value="3">Tokyo · Azure</option>
          </select>
          <select
            aria-label="Demo role"
            value={role}
            onChange={(e) => switchTo(node.id, e.currentTarget.value as Status['role'])}
          >
            <option value="admin">Admin</option>
            <option value="writer">Writer</option>
            <option value="reader">Reader</option>
          </select>
          <button
            title="Simulate an order from another client"
            onClick={async () => {
              const id = String(state.nextId++)
              const api = simulation(peers[2], 'writer')
              try {
                await api.write('orders', 'insert', [order('coral', id, 'Portland', '84.90', 'Received')])
                announce('Sample order #' + id + ' added')
              } catch {
                announce('Order ID in use. Try again.')
              }
            }}
          >
            <Plus />
            Send order
          </button>
          <button
            aria-label="Restore demo backup"
            title="Restore a demo backup"
            onClick={() => {
              if (role !== 'admin') {
                announce('Switch to admin to restore.')
                return
              }
              const snapshot = state.backup
              if (!snapshot) {
                announce('Create a backup in Recovery.')
                return
              }
              if (snapshot.groups.some((id) => !includes(id, node.id))) {
                announce('Use an eligible peer to restore.')
                return
              }
              state.rows = [
                ...state.rows.filter((r) => !snapshot.groups.includes(group(r))),
                ...structuredClone(snapshot.rows),
              ]
              state.events = []
              for (const id of snapshot.groups) state.revision[id]++
              setSession(connect(node.id, role))
              announce('Sample rows restored')
            }}
          >
            <ArchiveRestore />
          </button>
          <button
            aria-label="Reset demo"
            title="Reset demo"
            onClick={() => {
              state = seed()
              switchTo(2, 'admin')
              location.hash = '/home'
            }}
          >
            <RotateCcw />
          </button>
        </div>
      </section>
      <Shell key={session.key} initial={session} signout={() => location.assign('../index.html')} />
    </>
  )
}
render(<Demo />, document.getElementById('app')!)
