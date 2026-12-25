import {
  ArrowRight,
  ArrowUpRight,
  ChevronRight,
  CircleCheck,
  ListFilter,
  Pencil,
  ShieldOff,
} from 'lucide-preact'
import { type Page } from './brands'
import { active, customers, type Customer } from './model.ts'
import { Cloud, Status, useBrand, useLinks, useStudio } from './ui'
import { ConsoleShell, PageHeading, AddPeerButton, WriteButton } from './navigation'
import { CustomerSelect, PeerMap, PeerTable, Peers, access } from './locations'
import { Metrics, TrafficChart } from './charts'
import { ClientOrders, SQL, EventFeed, Stream } from './data'
import { AddRuleButton, Matrix, CustomerInspector, Rules, RuleList } from './rules'
import { ActivityLog, Audit, Recovery, Telemetry } from './operations'
import { Postcard } from './postcards'

function LagoonOverview() {
  const { demo } = useStudio()
  const { admin } = useLinks()
  return (
    <>
      <PageHeading
        title="Cluster overview"
        detail={
          <Status on={active(demo).length === demo.peers.length}>
            {active(demo).length} of {demo.peers.length} peers active
          </Status>
        }
      >
        <button class="btn" onClick={() => admin('rules')}>
          <ListFilter size={16} />
          Residency
        </button>
        <AddPeerButton />
      </PageHeading>
      <PeerMap compact />
      <Metrics />
      <div class="content-grid">
        <TrafficChart />
        <ActivityLog compact />
      </div>
    </>
  )
}

function SignalOverview() {
  const { demo } = useStudio()
  const { admin } = useLinks()
  return (
    <>
      <PageHeading
        title="Traffic monitor"
        detail={
          <>
            <Status on={active(demo).length === demo.peers.length}>
              {active(demo).length} active peers
            </Status>
            <span>Simulated traffic</span>
          </>
        }
      >
        <button class="btn" onClick={() => admin('sql')}>
          SQL editor <ArrowUpRight size={16} />
        </button>
        <WriteButton label="Send a write" />
      </PageHeading>
      <Metrics />
      <div class="content-grid signal-columns">
        <div class="panel-stack">
          <TrafficChart />
          <PeerTable brief />
        </div>
        <EventFeed compact />
      </div>
    </>
  )
}

function ReefOverview() {
  const { demo, open, customer, setCustomer, setClient } = useStudio()
  const rule = demo.rules.find((r) => r.field === 'customer_id' && r.value === customer)
  const allowed = demo.peers.filter((p) => access(demo, p, customer).n > 0).length
  return (
    <>
      <div class="question">
        <div>
          <h1>Where do these orders live?</h1>
          <div class="customer-line">
            <span>Looking up</span>
            <CustomerSelect value={customer} onChange={(id) => setCustomer(id as Customer)} />
            <span>on {demo.peers.length} peers</span>
          </div>
        </div>
        <div class="actions">
          {rule ? (
            <button class="btn" onClick={() => open({ kind: 'rule', id: rule.id })}>
              <Pencil size={16} />
              Edit rule
            </button>
          ) : (
            <AddRuleButton forId={customer} />
          )}
          <AddPeerButton />
        </div>
      </div>
      <div class="postcard-grid">
        {demo.peers.map((p, i) => {
          const { label, n } = access(demo, p, customer)
          const ok = label === 'Allowed' || label === 'Partial'
          return (
            <article key={p.id} class="postcard-panel">
              <button
                class="bare location-title"
                onClick={() => open({ kind: 'peer', id: p.id })}
                title={'Inspect ' + p.city}
              >
                <Cloud name={p.provider} />
                <h2>{p.city}</h2>
                <span>{p.provider}</span>
                <ChevronRight size={18} />
              </button>
              <Postcard index={i} peer={p} />
              <div class="postcard-footer">
                <div class={ok ? 'can-read' : 'cannot-read'}>
                  {ok ? <CircleCheck /> : <ShieldOff />}
                  <strong>
                    {p.paused
                      ? 'Peer paused'
                      : ok
                        ? n + ' visible ' + (n === 1 ? 'order' : 'orders')
                        : 'No access'}
                  </strong>
                </div>
                <p>
                  {p.paused
                    ? 'Resume this peer to serve traffic.'
                    : !ok
                      ? 'No copies or client reads here.'
                      : label === 'Partial'
                        ? 'Some markets are excluded.'
                        : 'Clients can read and write here.'}
                </p>
                <button
                  class="link"
                  onClick={() => {
                    setClient(p.id)
                    document.querySelector('.client-orders')?.scrollIntoView({ block: 'center' })
                  }}
                >
                  Check client view <ArrowRight size={16} />
                </button>
              </div>
            </article>
          )
        })}
      </div>
      <p class="reef-recap" role="status">
        {allowed} of {demo.peers.length} peers can serve orders for {customers[customer]}.
      </p>
      <div class="content-grid">
        <ClientOrders customer={customer} />
        <ActivityLog compact />
      </div>
    </>
  )
}
function MeridianOverview() {
  const { demo } = useStudio()
  const { admin } = useLinks()
  const count = demo.rules.filter((r) => r.enabled).length
  return (
    <>
      <PageHeading
        title="Policy desk"
        detail={
          count + ' active ' + (count === 1 ? 'rule' : 'rules') + ' across ' + demo.peers.length + ' peers'
        }
      >
        <button class="btn" onClick={() => admin('audit')}>
          Audit log <ArrowUpRight size={16} />
        </button>
        <AddRuleButton />
      </PageHeading>
      <div class="policy-layout">
        <div class="panel-stack">
          <Matrix />
          <RuleList compact />
          <ActivityLog compact />
        </div>
        <CustomerInspector />
      </div>
    </>
  )
}
const homes = {
  lagoon: LagoonOverview,
  signal: SignalOverview,
  reef: ReefOverview,
  meridian: MeridianOverview,
}
const views = {
  peers: Peers,
  rules: Rules,
  sql: SQL,
  stream: Stream,
  telemetry: Telemetry,
  audit: Audit,
  recovery: Recovery,
}
export function Admin({ preview = false }: { preview?: boolean }) {
  const brand = useBrand()
  const { route } = useStudio()
  const page = preview ? 'home' : (route.page as Page)
  const Current = page === 'home' ? homes[brand] : views[page]
  return (
    <ConsoleShell page={page}>
      <Current />
    </ConsoleShell>
  )
}
