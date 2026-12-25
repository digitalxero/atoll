import { useState } from 'preact/hooks'
import { ChevronRight, MapPin, ShieldOff } from 'lucide-preact'
import { assets } from './brands'
import {
  type Peer,
  type Customer,
  type Demo,
  catalog,
  customerIds,
  customers,
  clientRows,
  canStore,
  markets,
} from './model.ts'
import { Cloud, Select, Status, useLinks, useStudio } from './ui'
import { AddPeerButton, PageHeading } from './navigation'

export function CustomerSelect({
  all = false,
  value,
  onChange,
}: {
  all?: boolean
  value: string
  onChange: (id: string) => void
}) {
  return (
    <Select label="Customer" value={value} onChange={onChange}>
      {all && <option value="all">All customers</option>}
      {customerIds.map((id) => (
        <option key={id} value={id}>
          {customers[id]} ({id})
        </option>
      ))}
    </Select>
  )
}
export function PeerSelect({
  value,
  onChange,
  label = 'Client peer',
  activeOnly = false,
}: {
  value: string
  onChange: (id: string) => void
  label?: string
  activeOnly?: boolean
}) {
  const { demo } = useStudio()
  return (
    <Select label={label} value={value} onChange={onChange}>
      {demo.peers
        .filter((p) => !activeOnly || !p.paused)
        .map((p) => (
          <option value={p.id} key={p.id}>
            {p.city} · {p.provider}
            {p.paused ? ' (paused)' : ''}
          </option>
        ))}
    </Select>
  )
}

export function access(demo: Demo, peer: Peer, id: Customer) {
  const allowed = markets.filter((market) => canStore(demo.rules, peer, { customer_id: id, market }))
  const n = clientRows(demo, peer.id).filter((r) => r.customer_id === id).length
  const label = peer.paused
    ? 'Paused'
    : !allowed.length
      ? 'Excluded'
      : allowed.length === markets.length
        ? 'Allowed'
        : 'Partial'
  return { label, n, allowed } as const
}
const mapPoint = (p: Peer) => ({ x: ((p.lon + 180) * 960) / 360, y: ((80 - p.lat) * 960) / 360 })
function arc(a: Peer, b: Peer) {
  const from = mapPoint(a),
    to = mapPoint(b)
  const peak = Math.max(-38, Math.min(from.y, to.y) - Math.abs(from.x - to.x) * 0.21)
  return 'M' + from.x + ' ' + from.y + ' Q' + (from.x + to.x) / 2 + ' ' + peak + ' ' + to.x + ' ' + to.y
}
export function PeerMap({ compact = false }: { compact?: boolean }) {
  const { demo, open, customer, setCustomer } = useStudio()
  const [filtered, filter] = useState(false)
  const peers = demo.peers
  const nodes = peers.map((p) => ({
    ...p,
    ...mapPoint(p),
    state: filtered ? access(demo, p, customer).label : p.paused ? 'Paused' : 'Active',
  }))
  const eligible = nodes.filter((p) => p.state !== 'Excluded' && !p.paused).sort((a, b) => a.lon - b.lon)
  const small = peers.length > 3
  return (
    <section class={'panel peer-map ' + (compact ? 'map-compact' : '')}>
      <header class="panel-top">
        <h2>Peer network</h2>
        <CustomerSelect
          all
          value={filtered ? customer : 'all'}
          onChange={(v) => {
            filter(v !== 'all')
            if (v !== 'all') setCustomer(v as Customer)
          }}
        />
      </header>
      <div class="world">
        <div class="map-plot">
          <svg viewBox="0 0 960 384" aria-hidden="true" preserveAspectRatio="none">
            <path
              d={assets.dots}
              stroke-linecap="round"
              fill="none"
              stroke-width="3.75"
              stroke="currentColor"
            />
            {eligible.length > 1 &&
              eligible.map((p, i) => {
                const next = eligible[(i + 1) % eligible.length]
                if (i > 0 && eligible.length === 2) return null
                return (
                  <path
                    key={p.id}
                    d={
                      i === eligible.length - 1
                        ? 'M' +
                          p.x +
                          ' ' +
                          p.y +
                          ' Q' +
                          (p.x + next.x) / 2 +
                          ' ' +
                          Math.max(p.y, next.y, 230) +
                          ' ' +
                          next.x +
                          ' ' +
                          next.y
                        : arc(p, next)
                    }
                    stroke="var(--accent)"
                    stroke-opacity=".82"
                    stroke-width="1.6"
                    fill="none"
                    stroke-dasharray={i === eligible.length - 1 ? '4 4' : ''}
                    vector-effect="non-scaling-stroke"
                  />
                )
              })}
          </svg>
          {nodes.map((p, i) => (
            <button
              class={
                'bare map-pin ' +
                (p.paused || p.state === 'Excluded' ? 'inactive ' : '') +
                (small ? 'simple' : '')
              }
              key={p.id}
              style={{ left: p.x / 9.6 + '%', top: p.y / 3.84 + '%' }}
              title={p.city + ' · ' + p.state}
              aria-label={'Inspect ' + p.city + ' · ' + p.state}
              onClick={() => open({ kind: 'peer', id: p.id })}
            >
              <span class="pin-dot">{small ? i + 1 : ''}</span>
              <b>{p.city}</b>
            </button>
          ))}
        </div>
        <div class="map-legend">
          <span class="dot" />
          {eligible.length} of {peers.length}{' '}
          {filtered ? 'can serve ' + customers[customer] : 'peers active'}
        </div>
      </div>
      <div class="peer-shelf">
        {nodes.map((p, i) => (
          <button key={p.id} class="bare peer-chip" onClick={() => open({ kind: 'peer', id: p.id })}>
            {small && <span class="peer-index">{i + 1}</span>}
            <Cloud name={p.provider} />
            <div>
              <strong>{p.city}</strong>
              <small>
                {p.provider} · {p.id}
              </small>
            </div>
            {p.state === 'Excluded' ? (
              <ShieldOff class="blocked" size={17} />
            ) : (
              <Status on={!p.paused}>
                {p.state === 'Partial' ? 'Partial' : p.paused ? 'Paused' : p.ms + ' ms'}
              </Status>
            )}
            <ChevronRight size={15} />
          </button>
        ))}
      </div>
    </section>
  )
}
export function PeerTable({ brief = false }: { brief?: boolean }) {
  const { demo, open } = useStudio()
  const { admin } = useLinks()
  return (
    <section class="panel peer-table">
      <header class="panel-top">
        <h2>{brief ? 'Peer health' : 'Peer details'}</h2>
        {brief && (
          <button class="link" onClick={() => admin('peers')}>
            Manage
            <ChevronRight size={15} />
          </button>
        )}
      </header>
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>Peer</th>
              <th>Status</th>
              <th>Orders</th>
              <th>Latency</th>
              <th>CPU</th>
              <th>
                <span class="sr-only">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {demo.peers.map((p) => (
              <tr key={p.id} class="click-row" onClick={() => open({ kind: 'peer', id: p.id })}>
                <td>
                  <button class="bare cell-title" title={'Inspect ' + p.city}>
                    <Cloud name={p.provider} />
                    <span>
                      {p.city}{' '}
                      <small>
                        {p.provider} · {p.id}
                      </small>
                    </span>
                  </button>
                </td>
                <td>
                  <Status on={!p.paused} />
                </td>
                <td>{p.paused ? '—' : clientRows(demo, p.id).length}</td>
                <td>{p.paused ? '—' : p.ms + ' ms'}</td>
                <td>
                  {p.paused ? (
                    '—'
                  ) : (
                    <div class="load-line">
                      <i>
                        <b style={{ width: p.cpu + '%' }} />
                      </i>
                      {p.cpu}%
                    </div>
                  )}
                </td>
                <td>
                  <ChevronRight size={15} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  )
}
export function Peers() {
  const { demo } = useStudio()
  return (
    <>
      <PageHeading title="Peers" detail="Inspect a replica, pause traffic or add another location.">
        <AddPeerButton />
      </PageHeading>
      <PeerMap />
      {demo.peers.length === catalog.length && (
        <p class="hint">
          <MapPin size={16} />
          All eight sandbox locations have been added.
        </p>
      )}
      <PeerTable />
    </>
  )
}
