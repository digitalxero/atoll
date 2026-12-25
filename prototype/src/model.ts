// Everything here is a local demonstration. Client reads, writes and subscriptions
// share one placement predicate, including the checks after an administrative edit.
export const providers = ['AWS', 'GCP', 'Azure', 'Private'] as const
export type Provider = (typeof providers)[number]
export const customers = { x: 'Kelp Works', tide: 'Tide Studio', pip: 'Pip Supply', mira: 'Mira Travel' }
export type Customer = keyof typeof customers
export const customerIds = Object.keys(customers) as Customer[]
export const markets = ['EU', 'US', 'APAC'] as const
export type Market = (typeof markets)[number]
export const fields = ['customer_id', 'market'] as const
export type Field = (typeof fields)[number]
export type Rule = {
  id: number
  field: Field
  value: string
  excluded: Provider[]
  enabled: boolean
}
export type Peer = {
  id: string
  city: string
  provider: Provider
  lon: number
  lat: number
  ms: number
  paused: boolean
  cpu: number
}
export const catalog: Peer[] = [
  { id: 'us-west-2', city: 'Oregon', provider: 'AWS', lon: -121, lat: 45, ms: 12, cpu: 55, paused: false },
  {
    id: 'europe-west3',
    city: 'Frankfurt',
    provider: 'GCP',
    lon: 8.7,
    lat: 50.1,
    ms: 16,
    cpu: 48,
    paused: false,
  },
  {
    id: 'japaneast',
    city: 'Tokyo',
    provider: 'Azure',
    lon: 139.7,
    lat: 35.7,
    ms: 19,
    cpu: 41,
    paused: false,
  },
  {
    id: 'dc-sin-1',
    city: 'Singapore',
    provider: 'Private',
    lon: 103.8,
    lat: 1.3,
    ms: 14,
    cpu: 24,
    paused: false,
  },
  {
    id: 'sa-east-1',
    city: 'São Paulo',
    provider: 'AWS',
    lon: -46.6,
    lat: -23.5,
    ms: 22,
    cpu: 37,
    paused: false,
  },
  { id: 'us-central1', city: 'Iowa', provider: 'GCP', lon: -93, lat: 41.9, ms: 11, cpu: 30, paused: false },
  {
    id: 'australiaeast',
    city: 'Sydney',
    provider: 'Azure',
    lon: 151.2,
    lat: -33.8,
    ms: 15,
    cpu: 28,
    paused: false,
  },
  {
    id: 'dc-cpt-1',
    city: 'Cape Town',
    provider: 'Private',
    lon: 18.4,
    lat: -33.9,
    ms: 23,
    cpu: 21,
    paused: false,
  },
]
export type Placement = { customer_id: Customer; market: Market }
export type Order = Placement & {
  id: number
  total: number
  status: 'paid' | 'pending' | 'shipped'
  origin: string
  time: number
}
export const destinations = ['Prometheus', 'Grafana', 'Datadog', 'Splunk', 'Custom OTLP'] as const
export type Destination = (typeof destinations)[number]
export type Snapshot = { id: number; rows: Order[]; at: number }
export type Log = {
  title: string
  detail: string
  at: number
  kind: 'Placement' | 'Topology' | 'Data' | 'Observability' | 'Recovery'
}
export type Demo = {
  peers: Peer[]
  orders: Order[]
  rules: Rule[]
  logs: Log[]
  nextId: number
  snapshots: Snapshot[]
  sinks: Destination[]
  threshold: number
}
export function initialDemo(now = Date.now()): Demo {
  const sample: [Customer, Market, number, Order['status'], number][] = [
    ['x', 'EU', 128, 'paid', 1],
    ['tide', 'US', 420, 'shipped', 0],
    ['mira', 'APAC', 96, 'paid', 2],
    ['pip', 'EU', 313, 'pending', 1],
    ['x', 'APAC', 262, 'shipped', 2],
    ['mira', 'US', 84, 'pending', 0],
    ['tide', 'EU', 157, 'paid', 1],
    ['pip', 'US', 79, 'shipped', 0],
    ['x', 'EU', 640, 'pending', 1],
    ['mira', 'APAC', 218, 'paid', 2],
    ['tide', 'US', 146, 'paid', 0],
    ['pip', 'EU', 172, 'paid', 1],
  ]
  const orders = sample.map(([customer_id, market, total, status, peer], i) => ({
    id: 4812 - i,
    customer_id,
    market,
    total,
    status,
    origin: catalog[peer].id,
    time: now - 1000 * (5 + i * 9),
  }))
  return {
    orders,
    nextId: 4813,
    peers: catalog.slice(0, 3),
    rules: [{ id: 1, field: 'customer_id', value: 'x', excluded: ['AWS'], enabled: true }],
    logs: [
      {
        title: 'Residency rule enabled',
        detail: "customer_id = 'x' excludes AWS",
        kind: 'Placement',
        at: now - 180000,
      },
      { title: 'Added Tokyo', detail: 'Azure / japaneast', kind: 'Topology', at: now - 480000 },
      {
        title: 'Telemetry connected',
        detail: 'Prometheus and Grafana',
        kind: 'Observability',
        at: now - 610000,
      },
      { title: 'Cluster created', detail: 'coral-prod', kind: 'Topology', at: now - 780000 },
    ],
    snapshots: [{ id: 1, rows: orders.slice(3), at: now - 30000 }],
    sinks: ['Prometheus', 'Grafana'],
    threshold: 70,
  }
}
export const labelRule = (r: Pick<Rule, 'value' | 'field'>) => r.field + " = '" + r.value + "'"
export const active = (demo: Demo) => demo.peers.filter((p) => !p.paused)
export const values = (field: Field): readonly string[] => (field === 'market' ? markets : customerIds)
export const matches = (row: Placement, rule: Rule) => rule.enabled && row[rule.field] === rule.value
export function canStore(rules: Rule[], peer: Peer, row: Placement) {
  return !rules.some((rule) => matches(row, rule) && rule.excluded.includes(peer.provider))
}
export function clientRows(demo: Demo, peerId: string) {
  const peer = demo.peers.find((p) => p.id === peerId)
  if (!peer || peer.paused) return []
  return demo.orders.filter((row) => canStore(demo.rules, peer, row))
}
export function coverageError(demo: Demo) {
  const peers = active(demo)
  if (!peers.length) return 'Keep at least one peer active.'
  // Check the entire sample domain, so overlapping rules also cover future rows.
  for (const customer_id of customerIds)
    for (const market of markets) {
      if (!peers.some((p) => canStore(demo.rules, p, { customer_id, market }))) {
        return (
          'No active peer could serve ' +
          customers[customer_id] +
          ' in ' +
          market +
          '. Keep a matching peer active or change the exclusions.'
        )
      }
    }
  return ''
}
export function withRule(demo: Demo, rule: Rule): Demo {
  if (
    !values(rule.field).includes(rule.value) ||
    !rule.excluded.length ||
    rule.excluded.some((p) => !providers.includes(p))
  ) {
    throw new Error('Select a valid match and at least one location to exclude.')
  }
  if (demo.rules.some((r) => r.id !== rule.id && r.field === rule.field && r.value === rule.value)) {
    throw new Error('A rule for this value already exists. Edit that rule instead.')
  }
  return {
    ...demo,
    rules: [...demo.rules.filter((r) => r.id !== rule.id), rule].sort((a, b) => a.id - b.id),
  }
}
export const withPause = (demo: Demo, id: string): Demo => ({
  ...demo,
  peers: demo.peers.map((p) => (p.id === id ? { ...p, paused: !p.paused } : p)),
})
export function writeOrder(
  demo: Demo,
  origin: string,
  row: Placement,
  total: number,
  now = Date.now(),
): Demo {
  const peer = demo.peers.find((p) => p.id === origin)
  if (!peer || peer.paused) throw new Error('Choose an active peer to write this order.')
  if (!customerIds.includes(row.customer_id) || !markets.includes(row.market))
    throw new Error('Choose a sample customer and market.')
  if (!canStore(demo.rules, peer, row))
    throw new Error('Residency rule blocks this write at ' + peer.city + '. Choose a permitted peer.')
  if (!Number.isInteger(total) || total < 1 || total > 99999)
    throw new Error('Enter a whole dollar amount from 1 to 99,999.')
  const order: Order = { ...row, origin, total, id: demo.nextId, time: now, status: 'paid' }
  return { ...demo, orders: [order, ...demo.orders], nextId: demo.nextId + 1 }
}
export function restoreSnapshot(demo: Demo, id: number): Demo {
  const snapshot = demo.snapshots.find((s) => s.id === id)
  if (!snapshot) throw new Error('Choose an existing snapshot.')
  // Current exclusions and the monotonic order ID survive a restore.
  return { ...demo, orders: snapshot.rows }
}
export function record(
  demo: Demo,
  kind: Log['kind'],
  title: string,
  detail: string,
  at = Date.now(),
): Demo {
  const invalid = coverageError(demo)
  if (invalid) throw new Error(invalid)
  return { ...demo, logs: [{ kind, title, detail, at }, ...demo.logs] }
}
export function peerName(id: string) {
  return catalog.find((p) => p.id === id)?.city || id
}
export const timeLabel = (timestamp: number) => new Date(timestamp).toISOString().slice(11, 19)
export const count = (n: number) => n.toLocaleString('en-US')
export const sqlColumns = ['id', 'customer_id', 'market', 'total', 'status', 'origin'] as const
export type Column = (typeof sqlColumns)[number]
export type Result = { cols: string[]; rows: (number | string)[][] }
export const defaultSQL = "SELECT * FROM orders\nWHERE customer_id = 'x';"
export function selectOrders(demo: Demo, peerId: string, query: string): Result {
  if (!active(demo).some((p) => p.id === peerId))
    throw new Error('This peer is paused. Choose an active location.')
  const statement = query.trim().replace(/;$/, '').trim()
  const pattern =
    /^select\s+(\*|count\s*\(\s*\*\s*\)|[\w]+(?:\s*,\s*[\w]+)*)\s+from\s+orders(?:\s+where\s+(\w+)\s*=\s*(?:'([^']*)'|(\d+)))?(?:\s+order\s+by\s+(\w+)(?:\s+(asc|desc))?)?(?:\s+limit\s+(\d+))?$/i
  const parts = pattern.exec(statement)
  if (!parts)
    throw new Error(
      "This demo accepts one SELECT from orders. Try SELECT * FROM orders WHERE customer_id = 'x';",
    )
  const [, select, key, quoted, number, order, direction, limit] = parts
  const column = (v: string) => {
    const col = v.toLowerCase() as Column
    if (!sqlColumns.includes(col))
      throw new Error('Unknown column “' + v + '”. Try ' + sqlColumns.join(', ') + '.')
    return col
  }
  let rows = clientRows(demo, peerId)
  if (key) {
    const col = column(key)
    rows = rows.filter((r) => String(r[col]) === (quoted ?? number))
  }
  if (order) {
    const col = column(order),
      sign = direction?.toLowerCase() === 'desc' ? -1 : 1
    rows.sort((a, b) => (a[col] === b[col] ? 0 : a[col] > b[col] ? sign : -sign))
  }
  const cap = limit === undefined ? rows.length : Number(limit)
  if (/^count\s*\(/i.test(select))
    return { cols: ['count'], rows: limit !== undefined && Number(limit) === 0 ? [] : [[rows.length]] }
  const cols = select === '*' ? [...sqlColumns] : select.split(/\s*,\s*/).map(column)
  return { cols, rows: rows.slice(0, cap).map((row) => cols.map((col) => row[col])) }
}
