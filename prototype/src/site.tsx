import { useRef, useState } from 'preact/hooks'
import {
  ArrowRight,
  ArrowUpRight,
  Check,
  ChevronDown,
  CircleSlash2,
  Database,
  LockKeyhole,
  Network,
  ShieldCheck,
  SlidersHorizontal,
} from 'lucide-preact'
import { assets, type SitePage } from './brands'
import {
  type Customer,
  catalog,
  customers,
  customerIds,
  canStore,
  type Provider,
  type Rule,
  destinations,
} from './model.ts'
import { ButtonGroup, Cloud, CopyButton, Logo, Select, useBrand, useLinks, useStudio } from './ui'
import { LagoonHero, SignalHero, ReefHero, MeridianHero, sections } from './heroes'
import { SiteHeader } from './heroes'

const clientExamples = {
  TypeScript:
    "const db = await Atoll.connect(endpoint);\n\nconst orders = db.table('orders');\norders.subscribe(change => {\n  console.log(change.row);\n});",
  Go: 'db, err := atoll.Connect(ctx, endpoint)\nif err != nil {\n    return err\n}\nreturn db.Subscribe(ctx, "orders", func(c atoll.Change) {\n    log.Print(c.Row())\n})',
  Rust: 'let db = Atoll::connect(endpoint).await?;\nlet mut orders = db.subscribe("orders").await?;\n\nwhile let Some(change) = orders.next().await {\n    println!("{:?}", change?.row());\n}',
  Python:
    'async with atoll.connect(endpoint) as db:\n    async for change in db.subscribe("orders"):\n        print(change.row)',
  PostgreSQL: "SELECT id, customer_id, total\nFROM orders\nWHERE customer_id = 'x'\nORDER BY id DESC;",
}
const languages = Object.keys(clientExamples) as (keyof typeof clientExamples)[]
export function Samples({ compact = false }: { compact?: boolean }) {
  const [lang, choose] = useState<keyof typeof clientExamples>(compact ? 'PostgreSQL' : 'TypeScript')
  const { admin } = useLinks()
  return (
    <section class="samples">
      <ButtonGroup label="Code sample" items={languages} value={lang} change={choose} />
      <div class="editor">
        <div class="editor-head">
          <span>{lang === 'PostgreSQL' ? 'orders.sql' : 'Subscribe to orders'}</span>
          <CopyButton text={clientExamples[lang]} label="Copy code" />
        </div>
        <pre tabIndex={0}>
          <code>{clientExamples[lang]}</code>
        </pre>
      </div>
      <p>
        {lang === 'PostgreSQL'
          ? 'Example query for the demo table. Full PostgreSQL wire compatibility is a design goal.'
          : 'Illustrative ' + lang + ' API. These SDKs are planned and the code is a sketch.'}
      </p>
      {!compact && (
        <button class="link" onClick={() => admin(lang === 'PostgreSQL' ? 'sql' : 'stream')}>
          Try the {lang === 'PostgreSQL' ? 'SQL editor' : 'changefeed'} <ArrowUpRight />
        </button>
      )}
    </section>
  )
}

function PlacementLab() {
  const [customer, setCustomer] = useState<Customer>('x')
  const [excluded, setExcluded] = useState<Provider>('AWS')
  const { admin } = useLinks()
  const brand = useBrand()
  const rule: Rule = { id: 1, field: 'customer_id', value: 'x', excluded: [excluded], enabled: true }
  return (
    <section class="placement-lab web-section">
      <div class="web-intro">
        <h2>
          {brand === 'reef'
            ? 'Where can this order live?'
            : brand === 'signal'
              ? 'Filter at the peer.'
              : brand === 'meridian'
                ? 'A boundary for one customer.'
                : 'One table. Different shores.'}
        </h2>
        <p>
          Exclude a cloud for customer <code>x</code>. Then switch customers to see which peers can store
          and serve each order.
        </p>
        <button class="link" onClick={() => admin('rules')}>
          Manage residency in the console <ArrowUpRight />
        </button>
      </div>
      <div class="lab-panel">
        <div class="lab-fields">
          <label class="field">
            Exclude for x
            <Select
              label="Exclude a cloud for x"
              value={excluded}
              onChange={(v) => setExcluded(v as Provider)}
            >
              {catalog.slice(0, 3).map((p) => (
                <option key={p.id}>{p.provider}</option>
              ))}
            </Select>
          </label>
          <label class="field">
            View customer
            <Select label="View customer" value={customer} onChange={(v) => setCustomer(v as Customer)}>
              {customerIds.map((id) => (
                <option key={id} value={id}>
                  {customers[id]} ({id})
                </option>
              ))}
            </Select>
          </label>
        </div>
        <div class="lab-peers" aria-live="polite">
          {catalog.slice(0, 3).map((peer) => {
            const allowed = canStore([rule], peer, { customer_id: customer, market: 'EU' })
            return (
              <div key={peer.id} class={allowed ? '' : 'excluded'}>
                <div>
                  <Cloud name={peer.provider} />
                  <strong>{peer.provider}</strong>
                </div>
                <span>{peer.city}</span>
                <b>
                  {allowed ? <Check size={15} /> : <CircleSlash2 size={15} />}
                  {allowed ? 'Read & write' : 'No access'}
                </b>
              </div>
            )
          })}
        </div>
        <small>Independent example. Changing this rule leaves your console untouched.</small>
      </div>
    </section>
  )
}
const platform = [
  {
    title: 'Write to any eligible peer',
    copy: 'An application can send an order to Oregon, Frankfurt or Tokyo. A residency rule narrows which peers may accept it.',
    icon: Network,
    page: 'peers',
  },
  {
    title: 'Keep one logical table',
    copy: 'The order has one identity. A restricted peer should have no copy and return no matching row to its clients.',
    icon: Database,
    page: 'sql',
  },
  {
    title: 'Deliver the committed change',
    copy: 'A permitted subscriber receives an event after the write. The same placement rule filters reads and subscriptions.',
    icon: ShieldCheck,
    page: 'stream',
  },
] as const
function Architecture() {
  const { admin } = useLinks()
  return (
    <>
      <section class="web-section web-explain">
        {platform.map(({ title, copy, icon: Icon, page }) => (
          <article key={title}>
            <Icon size={26} />
            <h3>{title}</h3>
            <p>{copy}</p>
            <button class="link" onClick={() => admin(page)}>
              {page === 'peers' ? 'Inspect peers' : page === 'sql' ? 'Query orders' : 'Watch changes'}
              <ArrowUpRight />
            </button>
          </article>
        ))}
      </section>
      <PlacementLab />
      <div class="web-section web-footnote">
        <p>
          The proposed engine uses Rust with unsafe code forbidden. The prototype illustrates placement and
          access decisions. A protocol for conflicts, global constraints and recovery still needs design and
          verification.
        </p>
      </div>
    </>
  )
}
const capabilities = [
  {
    topic: 'Telemetry and autoscaling',
    copy: 'Publish metrics and traces with OpenTelemetry. Route signals to Prometheus, Grafana, Datadog or Splunk, or export to an OTLP collector. Expose load by provider and region to external autoscalers.',
    action: 'Set a demo threshold',
    page: 'telemetry',
  },
  {
    topic: 'Placement and access',
    copy: 'Apply row placement to replication, reads and live subscriptions. Extend it to backups and restores. Give each operator a least-privilege role through enterprise sign-on and record every policy change.',
    action: 'Edit a rule',
    page: 'rules',
  },
  {
    topic: 'Recovery and retention',
    copy: 'Plan for point-in-time recovery, region loss and tested restores. In the demo, restore the orders table under the rules that apply today.',
    action: 'Try a snapshot',
    page: 'recovery',
  },
  {
    topic: 'Audit and operations',
    copy: 'Track topology, data and policy changes. Export a record for review. Production planning also covers tenant isolation, key rotation, version upgrades, quotas and incident response.',
    action: 'Explore the audit log',
    page: 'audit',
  },
] as const
function Enterprise() {
  const { admin } = useLinks()
  return (
    <section class="web-section enterprise-body">
      <div class="web-intro">
        <h2>Operations across clouds</h2>
        <p>Explore the proposed controls in a local sandbox. All connections and signals are simulated.</p>
        <div class="integration-line">
          {destinations.slice(0, 4).map((v) => (
            <span key={v}>{v}</span>
          ))}
        </div>
      </div>
      <div>
        {capabilities.map(({ topic, copy, action, page }, i) => (
          <details key={topic} open={i === 0}>
            <summary>
              {topic}
              <ChevronDown />
            </summary>
            <p>{copy}</p>
            <button class="link" onClick={() => admin(page)}>
              {action} <ArrowUpRight />
            </button>
          </details>
        ))}
      </div>
    </section>
  )
}
function Clients() {
  return (
    <section class="web-section clients">
      <div class="web-intro">
        <h2>Start with a query or a subscription.</h2>
        <p>
          Use familiar SQL for a snapshot. Subscribe to a table for a stream of permitted changes. Compare
          the planned clients here.
        </p>
      </div>
      <Samples />
    </section>
  )
}
const intros = {
  architecture: [
    'A ring of active peers.',
    'Every eligible location can take writes. A placement rule decides where the row can go.',
  ],
  clients: [
    'From database to app.',
    'Explore the proposed TypeScript, Go, Rust and Python clients alongside PostgreSQL queries.',
  ],
  enterprise: [
    'Operations with boundaries.',
    'Run peers across AWS, GCP, Azure and your own data centers. Plan for access, observability and recovery from the start.',
  ],
}
function SitePageContent({ page }: { page: Exclude<SitePage, 'home'> }) {
  const brand = useBrand()
  const { site } = useLinks()
  return (
    <>
      <SiteHeader />
      <section class="story-head">
        <div>
          <button class="bare story-path" onClick={() => site()}>
            Atoll <ChevronDown size={15} />
            {sections[page]}
          </button>
          <h1>{intros[page][0]}</h1>
          <p>{intros[page][1]}</p>
        </div>
        {brand !== 'signal' ? (
          <img alt="" src={assets.art[brand]} />
        ) : (
          <div class="story-symbol">
            {page === 'architecture' ? (
              <Network />
            ) : page === 'clients' ? (
              <SlidersHorizontal />
            ) : (
              <LockKeyhole />
            )}
          </div>
        )}
      </section>
      {page === 'clients' ? <Clients /> : page === 'architecture' ? <Architecture /> : <Enterprise />}
    </>
  )
}
export function Site({ preview = false }: { preview?: boolean }) {
  const brand = useBrand()
  const { route, go } = useStudio()
  const { site, admin } = useLinks()
  const lab = useRef<HTMLDivElement>(null)
  const page = preview ? 'home' : (route.page as SitePage)
  const showLab = () =>
    lab.current?.scrollIntoView({
      behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth',
    })
  return (
    <div class={'website ' + (page === 'home' ? 'landing' : 'story')}>
      <main>
        {page === 'home' ? (
          <>
            {brand === 'lagoon' ? (
              <LagoonHero />
            ) : brand === 'signal' ? (
              <SignalHero />
            ) : brand === 'reef' ? (
              <ReefHero tryRule={showLab} />
            ) : (
              <MeridianHero />
            )}
            {!preview && (
              <>
                {brand === 'signal' && <Clients />}
                <div ref={lab} class="lab-anchor">
                  <PlacementLab />
                </div>
                {brand !== 'signal' && <Clients />}
                <section class="goal-banner">
                  <div>
                    <h2>Designed for 300,000 writes per second.</h2>
                    <p>That’s Atoll’s engineering target. Benchmark results are still to come.</p>
                  </div>
                  <button class="btn large" onClick={() => site('enterprise')}>
                    Enterprise plans <ArrowRight />
                  </button>
                </section>
              </>
            )}
          </>
        ) : (
          <SitePageContent page={page} />
        )}
      </main>
      {!preview && (
        <footer class="web-footer">
          <Logo action={() => site()} />
          <div>
            {(Object.keys(sections) as SitePage[]).slice(1).map((k) => (
              <button key={k} class="bare" onClick={() => site(k)}>
                {sections[k]}
              </button>
            ))}
            {!route.inStudio && (
              <button class="bare" onClick={() => go({ surface: 'identity', page: 'home' })}>
                Brand kit
              </button>
            )}
            <button class="link" onClick={() => admin()}>
              Open console <ArrowUpRight />
            </button>
          </div>
          <span>Atoll is a design concept. All data and connections are simulated.</span>
        </footer>
      )}
    </div>
  )
}
