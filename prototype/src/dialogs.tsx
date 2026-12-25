import { type ComponentChildren } from 'preact'
import { useState } from 'preact/hooks'
import {
  ArrowRight,
  ChevronRight,
  Database,
  Pause,
  Play,
  Plus,
  Radio,
  RotateCcw,
  Search,
  Unplug,
} from 'lucide-preact'
import { pages } from './brands'
import {
  active,
  canStore,
  catalog,
  clientRows,
  coverageError,
  customers,
  fields,
  labelRule,
  markets,
  peerName,
  providers,
  restoreSnapshot,
  timeLabel,
  values,
  withPause,
  withRule,
  writeOrder,
  type Customer,
  type Demo,
  type Field,
  type Market,
  type Provider,
  type Rule,
} from './model.ts'
import {
  Cloud,
  CopyButton,
  Dialog,
  Notice,
  Select,
  Status,
  useBrand,
  useLinks,
  useStudio,
  type ModalState,
} from './ui'
import { CustomerSelect, PeerSelect } from './locations'
import { Samples } from './site'
import { homes, links } from './navigation'
function Actions({ children }: { children: ComponentChildren }) {
  const { open } = useStudio()
  return (
    <div class="actions">
      <button class="btn" onClick={() => open(null)}>
        Cancel
      </button>
      {children}
    </div>
  )
}
function RuleEditor({ id, customer }: { id?: number; customer?: Customer }) {
  const { demo, commit, setCustomer } = useStudio()
  const current = demo.rules.find((r) => r.id === id)
  const available = (f: Field) =>
    values(f).find((v) => demo.rules.every((r) => r.id === id || r.field !== f || r.value !== v))
  const field = customer || available('customer_id') ? 'customer_id' : 'market'
  const [rule, set] = useState<Rule>(
    () =>
      current || {
        id: 1 + Math.max(0, ...demo.rules.map((r) => r.id)),
        field,
        value: customer || available(field) || values(field)[0],
        excluded: ['AWS'],
        enabled: true,
      },
  )
  function toggle(provider: Provider) {
    set({
      ...rule,
      excluded: rule.excluded.includes(provider)
        ? rule.excluded.filter((p) => p !== provider)
        : [...rule.excluded, provider],
    })
  }
  let candidate: Demo | undefined,
    warning = ''
  try {
    candidate = withRule(demo, rule)
    warning = coverageError(candidate)
  } catch (e) {
    warning = (e as Error).message
  }
  const submit = () => {
    if (!candidate || warning) return
    if (rule.field === 'customer_id') setCustomer(rule.value as Customer)
    commit(
      candidate,
      'Placement',
      current ? 'Residency rule updated' : 'Residency rule created',
      labelRule(rule) + ' excludes ' + rule.excluded.join(', ') + (rule.enabled ? '' : ' (disabled)'),
    )
  }
  return (
    <Dialog title={current ? 'Edit residency rule' : 'New residency rule'} size="wide">
      <p>Apply a rule to the orders table. It affects copies, reads, writes and live subscriptions.</p>
      <div class="rule-match">
        <label class="field">
          Field
          <Select
            label="Field"
            value={rule.field}
            onChange={(v) => {
              const f = v as Field
              set({ ...rule, field: f, value: available(f) || values(f)[0] })
            }}
          >
            {fields.map((f) => (
              <option key={f}>{f}</option>
            ))}
          </Select>
        </label>
        <span>=</span>
        <label class="field">
          Value
          <Select label="Value" value={rule.value} onChange={(value) => set({ ...rule, value })}>
            {values(rule.field).map((v) => (
              <option value={v} key={v}>
                {rule.field === 'customer_id' ? v + ' · ' + customers[v as Customer] : v}
              </option>
            ))}
          </Select>
        </label>
      </div>
      <fieldset class="rule-providers">
        <legend>Exclude matching orders from</legend>
        <div>
          {providers.map((p) => (
            <label key={p}>
              <input type="checkbox" checked={rule.excluded.includes(p)} onChange={() => toggle(p)} />
              <Cloud name={p} />
              {p === 'Private' ? 'Private DC' : p}
            </label>
          ))}
        </div>
      </fieldset>
      <button
        class="bare switch-label"
        role="switch"
        aria-checked={rule.enabled}
        onClick={() => set({ ...rule, enabled: !rule.enabled })}
      >
        <span class="switch" />
        Rule enabled
      </button>
      {candidate && (
        <div class="impact">
          <h3>Visible orders after saving</h3>
          <div>
            {candidate.peers.map((p) => {
              const before = clientRows(demo, p.id).length,
                after = clientRows(candidate!, p.id).length
              return (
                <div key={p.id}>
                  <span>{p.city}</span>
                  <strong>
                    {p.paused ? (
                      'Paused'
                    ) : (
                      <>
                        {before}
                        <ArrowRight size={14} />
                        {after}
                      </>
                    )}
                  </strong>
                </div>
              )
            })}
          </div>
        </div>
      )}
      {warning ? (
        <Notice warn>{warning}</Notice>
      ) : (
        <Notice>Every sample customer and market retains an active peer.</Notice>
      )}
      <Actions>
        <button class="btn primary" disabled={!!warning} onClick={submit}>
          {current ? 'Save changes' : 'Create rule'}
        </button>
      </Actions>
    </Dialog>
  )
}
function AddPeer() {
  const { demo, commit } = useStudio()
  const options = catalog.filter((p) => !demo.peers.some((v) => v.id === p.id))
  const [id, select] = useState(options[0]?.id)
  const peer = options.find((p) => p.id === id)
  if (!peer)
    return (
      <Dialog title="Add peer">
        <p>All sandbox locations are in use.</p>
      </Dialog>
    )
  const next = { ...demo, peers: [...demo.peers, peer] }
  const eligible = clientRows(next, peer.id).length
  return (
    <Dialog title="Add peer">
      <p>Choose a read/write location for coral-prod. Existing residency rules apply immediately.</p>
      <fieldset class="location-options">
        <legend class="sr-only">Available locations</legend>
        {options.map((p) => (
          <label key={p.id}>
            <input type="radio" name="location" checked={p.id === peer.id} onChange={() => select(p.id)} />
            <Cloud name={p.provider} />
            <span>
              {p.city}
              <small>
                {p.provider} · {p.id}
              </small>
            </span>
          </label>
        ))}
      </fieldset>
      <Notice>
        {peer.city} will receive {eligible} of {demo.orders.length} sample orders.
      </Notice>
      <Actions>
        <button
          class="btn primary"
          onClick={() => commit(next, 'Topology', 'Added ' + peer.city, peer.provider + ' · ' + peer.id)}
        >
          <Plus />
          Add peer
        </button>
      </Actions>
    </Dialog>
  )
}
function PeerDetail({ id }: { id: string }) {
  const { demo, setClient, setSql, commit, open, setWriter, writer } = useStudio()
  const { admin } = useLinks()
  const peer = demo.peers.find((p) => p.id === id)!
  const next = withPause(demo, id),
    invalid = coverageError(next)
  const rows = clientRows(demo, id)
  return (
    <Dialog title={peer.city + ' peer'}>
      <div class="peer-info">
        <Cloud name={peer.provider} />
        <div>
          {peer.provider}
          <small>{id}</small>
        </div>
        <Status on={!peer.paused} />
      </div>
      <div class="peer-readings">
        {[
          ['Local latency', peer.ms + ' ms'],
          ['CPU', peer.cpu + '%'],
          ['Visible orders', rows.length],
        ].map(([k, v]) => (
          <div key={k}>
            <span>{k}</span>
            <strong>{peer.paused ? '—' : v}</strong>
          </div>
        ))}
      </div>
      <div class="peer-rows">
        <h3>Client view</h3>
        {peer.paused ? (
          <p>Resume this peer to use the client.</p>
        ) : (
          <>
            <p>
              Query and subscribe as a client connected to {peer.city}. Only permitted orders will appear.
            </p>
            <div class="actions">
              <button
                class="btn"
                onClick={() => {
                  setClient(id)
                  setSql('SELECT * FROM orders;')
                  admin('sql')
                }}
              >
                <Database />
                Query here
              </button>
              <button
                class="btn"
                onClick={() => {
                  setClient(id)
                  admin('stream')
                }}
              >
                <Radio />
                Subscribe
              </button>
              <button
                class="btn"
                onClick={() => {
                  setWriter({ ...writer, peer: id })
                  open({ kind: 'write' })
                }}
              >
                <Plus />
                Write here
              </button>
            </div>
          </>
        )}
      </div>
      {invalid ? (
        <Notice warn>{invalid}</Notice>
      ) : (
        <p>
          {peer.paused
            ? 'Resuming makes eligible rows available again.'
            : 'Pausing takes this peer out of the demo until you resume it.'}
        </p>
      )}
      <div class="actions">
        <button class="btn" onClick={() => open(null)}>
          Close
        </button>
        <button
          class="btn primary"
          disabled={!!invalid}
          onClick={() => commit(next, 'Topology', (peer.paused ? 'Resumed ' : 'Paused ') + peer.city, id)}
        >
          {peer.paused ? <Play /> : <Pause />}
          {peer.paused ? 'Resume peer' : 'Pause peer'}
        </button>
      </div>
    </Dialog>
  )
}
function Writer() {
  const { demo, writer, setWriter, commit, client } = useStudio()
  const [customer_id, setId] = useState<Customer>(writer.customer)
  const [market, setMarket] = useState<Market>('EU')
  const [total, amount] = useState('125')
  const [origin, source] = useState(
    active(demo).some((p) => p.id === writer.peer) ? writer.peer : active(demo)[0].id,
  )
  const row = { customer_id, market }
  const eligible = active(demo).filter((p) => canStore(demo.rules, p, row))
  let error = ''
  try {
    writeOrder(demo, origin, row, Number(total))
  } catch (e) {
    error = (e as Error).message
  }
  const visible = eligible.some((p) => p.id === client)
  return (
    <Dialog title="New order">
      <p>
        Insert a paid sample order. The change appears immediately for subscribed clients on permitted
        peers.
      </p>
      <label class="field">
        Write from
        <PeerSelect label="Write from" value={origin} onChange={source} activeOnly />
      </label>
      <label class="field">
        Customer
        <CustomerSelect value={customer_id} onChange={(id) => setId(id as Customer)} />
      </label>
      <div class="dual-fields">
        <label class="field">
          Market
          <Select label="Market" value={market} onChange={(v) => setMarket(v as Market)}>
            {markets.map((m) => (
              <option key={m}>{m}</option>
            ))}
          </Select>
        </label>
        <label class="field">
          Total (USD)
          <input
            type="number"
            min="1"
            max="99999"
            step="1"
            value={total}
            onInput={(e) => amount(e.currentTarget.value)}
          />
        </label>
      </div>
      <div class="writer-destinations">
        <strong>Eligible peers</strong>
        {eligible.map((p) => (
          <span key={p.id}>{p.city}</span>
        ))}
      </div>
      {error ? (
        <Notice warn>{error}</Notice>
      ) : (
        <Notice>
          {visible
            ? 'The selected client in ' + peerName(client) + ' will receive this order.'
            : 'The selected client in ' + peerName(client) + ' cannot see this order.'}
        </Notice>
      )}
      <Actions>
        <button
          class="btn primary"
          disabled={!!error}
          onClick={() => {
            const next = writeOrder(demo, origin, row, Number(total))
            setWriter({ peer: origin, customer: customer_id })
            commit(
              next,
              'Data',
              'Order #' + demo.nextId + ' inserted',
              peerName(origin) + ' · ' + customers[customer_id],
            )
          }}
        >
          Insert order
        </button>
      </Actions>
    </Dialog>
  )
}
function Connect() {
  const { client, demo } = useStudio()
  const [id, setId] = useState(active(demo).some((p) => p.id === client) ? client : active(demo)[0].id)
  const endpoint = 'postgresql://demo@' + id + '.atoll.invalid:5432/coral'
  return (
    <Dialog title="Connect to coral-prod" size="wide">
      <p>
        This sandbox has no network endpoint. Use the example address to explore the proposed connection
        flow.
      </p>
      <label class="field">
        Peer
        <PeerSelect label="Connection peer" value={id} onChange={setId} activeOnly />
      </label>
      <div class="dsn">
        <code>{endpoint}</code>
        <CopyButton text={endpoint} label="Copy example address" iconOnly />
      </div>
      <Samples compact />
    </Dialog>
  )
}

function Commands() {
  const { open, demo } = useStudio()
  const { admin } = useLinks()
  const brand = useBrand()
  const [term, search] = useState('')
  const items = [
    ...pages.map((p) => ({
      label: p === 'home' ? homes[brand] : links[p].label,
      icon: links[p].icon,
      action: () => admin(p),
    })),
    ...demo.peers.map((p) => ({
      label: p.city + ' · ' + p.provider,
      icon: Database,
      action: () => open({ kind: 'peer', id: p.id }),
    })),
    { label: 'New order', icon: Plus, action: () => open({ kind: 'write' }) },
    { label: 'New rule', icon: Plus, action: () => open({ kind: 'rule' }) },
    { label: 'Add peer', icon: Plus, action: () => open({ kind: 'add' }) },
    { label: 'Connect', icon: Unplug, action: () => open({ kind: 'connect' }) },
    { label: 'Reset demo', icon: RotateCcw, action: () => open({ kind: 'reset' }) },
  ].filter((x) => x.label.toLowerCase().includes(term.trim().toLowerCase()))
  return (
    <Dialog title="Search console">
      <label class="command-field">
        <Search size={18} />
        <input
          type="search"
          aria-label="Search commands"
          autoFocus
          placeholder="Pages, peers or actions"
          value={term}
          onInput={(e) => search(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') items[0]?.action()
          }}
        />
      </label>
      <div class="command-options">
        {items.map(({ label, icon: Icon, action }) => (
          <button class="bare" key={label} onClick={action}>
            <Icon size={17} />
            {label}
            <ChevronRight size={15} />
          </button>
        ))}
        {!items.length && <p>No matches. Try “peer” or “SQL”.</p>}
      </div>
    </Dialog>
  )
}
export function AdminDialog({ modal }: { modal: ModalState }) {
  const { demo, commit, reset, route } = useStudio()
  switch (modal.kind) {
    case 'rule':
      return <RuleEditor id={modal.id} customer={modal.customer} />
    case 'add':
      return <AddPeer />
    case 'peer':
      return <PeerDetail id={modal.id} />
    case 'write':
      return <Writer />
    case 'connect':
      return <Connect />
    case 'commands':
      return <Commands />
    case 'remove': {
      const rule = demo.rules.find((r) => r.id === modal.id)!
      return (
        <Dialog title="Delete residency rule?">
          <p>
            Remove the exclusion on {labelRule(rule)}. Previously excluded peers may gain access, subject to
            any remaining rules.
          </p>
          <Actions>
            <button
              class="btn primary"
              onClick={() =>
                commit(
                  { ...demo, rules: demo.rules.filter((r) => r.id !== rule.id) },
                  'Placement',
                  'Residency rule deleted',
                  labelRule(rule),
                )
              }
            >
              Delete rule
            </button>
          </Actions>
        </Dialog>
      )
    }
    case 'reset':
      return (
        <Dialog title="Reset this demo?">
          <p>
            Restore the three original peers, sample orders and residency rule. This clears any changes and
            snapshots from this session.
            {route.inStudio && ' Your design picks and notes will stay.'}
          </p>
          <Actions>
            <button class="btn primary" onClick={reset}>
              <RotateCcw />
              Reset demo
            </button>
          </Actions>
        </Dialog>
      )
    case 'snapshot':
      return (
        <Dialog title="Create snapshot?">
          <p>
            Save the {demo.orders.length} current orders in this session. Closing or resetting the sandbox
            removes saved snapshots.
          </p>
          <Actions>
            <button
              class="btn primary"
              onClick={() => {
                const snapshot = { id: demo.snapshots.length + 1, rows: demo.orders, at: Date.now() }
                commit(
                  { ...demo, snapshots: [snapshot, ...demo.snapshots] },
                  'Recovery',
                  'Snapshot created',
                  'Snapshot ' + snapshot.id + ' · ' + snapshot.rows.length + ' orders',
                )
              }}
            >
              Create snapshot
            </button>
          </Actions>
        </Dialog>
      )
    case 'restore': {
      const snapshot = demo.snapshots.find((s) => s.id === modal.id)!
      return (
        <Dialog title="Restore snapshot?">
          <p>
            Replace all {demo.orders.length} current orders with the {snapshot.rows.length} orders saved at{' '}
            {timeLabel(snapshot.at)} UTC. Unsaved changes will be lost. Active rules will still apply.
          </p>
          <Actions>
            <button
              class="btn primary"
              onClick={() =>
                commit(
                  restoreSnapshot(demo, modal.id),
                  'Recovery',
                  'Snapshot restored',
                  'Snapshot ' + snapshot.id + ' · ' + snapshot.rows.length + ' orders',
                )
              }
            >
              Restore orders
            </button>
          </Actions>
        </Dialog>
      )
    }
    default:
      return null
  }
}
